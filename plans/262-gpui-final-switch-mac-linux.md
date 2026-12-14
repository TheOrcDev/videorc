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
- **State:** prepared, not started. No build, app launch, upload or web
  change was made for this plan.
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
- **Progress numbers** (`progress/numbers.mjs --dry --no-gh` on `88c0777bb`):
  Mac switch 87 % built, 77 % proven; Linux switch 93 % built, 89 % proven.
  `progress/checklist.json` was last edited on 2026-12-08, so it still counts
  S5.2-FEED and S5.4 as open; both are done (slice A1 fixes the file).

## Decisions this plan rests on, and the conflicts it surfaces

| Decision            | What it says                                                                                                        | What this plan does                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                        |
| ------------------- | ------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| D17 R1 (2026-11-28) | "The bridge release, the switch for everyone, stays one release for all three platforms."                           | **Conflict.** The owner's 2026-12-03 and 2026-12-14 asks split it: Mac and Linux now, Windows later. Plan 260's text still says one release for all three. Question Q1 asks the owner to confirm the split, and slice A1 writes it into plan 260. What the split costs is listed under [What the split needs](#what-the-split-needs).                                                                                                                                                                                      |
| D17 R3              | Installs that use an HTML banner stay on Electron at the bridge release until the page host ships.                  | **Stands.** The GPUI app still has no HTML banner page host: no CEF code exists, Import HTML is off (`crates/videorc-app-core/src/assets/view.rs:109`) and the app shows the D16 state (`crates/videorc-app-core/src/assets/copy.rs:65-70`). The backend can composite page frames (`crates/videorc-backend/src/compositor.rs:12327`), but only Electron main renders them (`crates/videorc-backend/src/html_overlay.rs:1-4`). R3 cannot be retired. On Linux R3 cannot hold anyone (there is no updater to hold): see Q5. |
| D17 R5              | The beta and the bridge wait for S4.M1 (a session survives an app crash).                                           | **Met on both.** macOS: M-CRASH-LIVE PASS on `5a5c7a349` (`evidence/m-crash-live/`). Linux: L-CRASH-LIVE PASS on ogre at `4b963b1a5`, SIGKILL and panic, stream gaps 91 and 87 ms, crash notice once (`evidence/linux-crash-live/README.md`). Both ran on debug builds; slice C6 repeats them on the release candidate.                                                                                                                                                                                                    |
| D15, D16            | The switch does not wait for cloud comparison checks, the page host or S7a/S13a; HTML banners show an honest state. | Unchanged.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 |
| D9                  | The room is required before Electron is deleted.                                                                    | Phase 6 is not in this plan: it waits for Windows.                                                                                                                                                                                                                                                                                                                                                                                                                                                                         |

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
  backend's `app_settings` with a one-time migration in Electron (S1.4). The
  Library lists Electron-era rows (fixture test, PR #2984).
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
   the switch, without being told. Slice B1.
2. **The live GPUI feed changes the order in `gpui.md`.** "The order" assumes
   a dark feed until the last step. The feed is now live for beta users, so
   the safe order is: publish the bridge V **above** what the GPUI feed serves
   (bridges then see an older version and stay), and make publishing V' the
   switch moment. Slice B2 adds a check that V is above the live GPUI feed's
   version, and B5 rewrites the order.
3. **Every later Electron Mac release must be a bridge build.** Held installs
   (R3) keep reading Electron's feed. A fix for them published without the
   marker would end the hold-and-move behaviour for whoever installs it.
   Slice B5 makes `dist:release:bridge` the only macOS Electron release
   command after the switch.
4. **A dark feed's wording.** On a 404 the GPUI app says "This build doesn't
   update itself", which is wrong; it is what every GPUI install would show if
   the owner turns the feed off to roll back. Slice B7.

### Order on release day (proposed, OWNER runs every step)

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
  1. The GPUI AppImage V' becomes the Linux Alpha download (create-only
     `releases/linux-alpha/<V'>-alpha.1/release.json`, an exact-candidate
     owner-waiver record, `VIDEORC_LINUX_DOWNLOAD_MANIFEST_OBJECT_KEY` through
     `pnpm release:web:redeploy`). Today GPUI AppImages are only on GitHub
     prereleases; `release-linux-alpha.yml` still builds Electron, and
     `gpui-linux-appimage.yml` (owner answer Q250) builds GPUI and publishes
     nothing. Whether `validate-linux-release-artifact.mjs` and
     `generate-linux-alpha-manifest.mjs` accept the GPUI AppImage is unknown
     (slice B6).
  2. A changelog entry `<V'>-alpha.1` that names `linux`. Betas 1 to 5 had
     none, so no Electron Linux user has been told about GPUI in the app.
  3. Data: the GPUI AppImage opens Electron's data in place (the same
     `~/.config/Videorc` and `~/.videorc`, the `videorc.desktop` entry and
     `videorc://`). S5.0-X-LINUX: crossover rehearsal 31/31 on Wayland and
     31/31 on X11 with rollback, and again on candidate `a4e219d2a`
     (Warchief lab, 2026-12-08).
  4. Both AppImages are built on Ubuntu 24.04, so the glibc floor (2.39) does
     not change for users.
- The recordings-folder gap (B1) applies on Linux too, and Linux has no
  bridge build to carry the fix: the fix must ship in an Electron Linux Alpha
  before the swap, or the GPUI app must read the old choice itself.

## Web changes (videorc-web, the owner merges and deploys)

- **Download default per platform.** Add a per-platform "app" setting next to
  `getPlatformDownloadAvailability` (`lib/download.ts:985`): macOS and Linux
  serve the GPUI build, Windows the Electron Alpha. The macOS manifest stays
  `releases/macos/latest/release.json` (written from the GPUI DMG by the GPUI
  release record) unless the owner prefers a separate key.
- **Keep the previous app downloadable for one cycle** (plan 260 rollback
  rule): a "previous version" link to the last Electron DMG and AppImage.
- **Retire the beta card** (`components/download/new-app-beta-card.tsx`); its
  copy also says "The beta doesn't update itself yet", which is no longer true
  on the Mac.
- **Feeds:** no change. `/api/updates/gpui/` already serves macOS, and the
  Electron routes keep serving Windows and the held Mac installs.
- **Changelog:** `/api/changelog` filters by version only. A GPUI entry for
  `[macos, linux]` is also returned to Windows Electron; the desktop decides
  what to show. Slice B5 checks Windows Electron's What's New ignores entries
  that do not name `windows`.

## What the split needs

What keeping Windows on Electron while Mac and Linux switch costs, for the
owner to confirm consciously (Q1):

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

- **V (bridge):** the next free plain version above everything published,
  `0.38.4` today. Proposed `0.39.0`, so the switch reads as a new line. Entry
  `changelog/0.39.0-beta.1.md`, `platforms: [macos]`, saying the next update
  brings the new app.
- **V' (GPUI):** V plus one patch, proposed `0.39.1`. Entries
  `0.39.1-beta.1` (`[macos]`) and `0.39.1-alpha.1` (`[linux]`).
- **Records:** `docs/releases/0.39.0.md` (bridge, macOS) and `0.39.1.md`
  (GPUI macOS and Linux) with the two source commits, as the Windows Alpha
  does. The GPUI release record (`pnpm release:record:gpui:macos`) covers the
  Mac half.

## Rollback

- **Before V' is published:** nothing has moved. Bridges on V sit on
  Electron. Remove or fix the GPUI files.
- **After V' (macOS):** set `VIDEORC_GPUI_UPDATE_FEED` off and redeploy. Every
  GPUI route answers 404: bridges that have not swapped yet stay on Electron,
  and GPUI installs stop receiving updates (beta users included). Installs
  already on GPUI stay there and are fixed forward with a higher version, or
  go back by downloading the previous Electron DMG (kept for one cycle). The
  UI never changes the backend schema, so Electron reads the same data.
- **A reverse bridge (not built, not proven):** the GPUI updater accepts any
  bundle signed by team `C2PA37RB58` with id `dev.theorcdev.videorc`
  (`crates/videorc-updater/src/signature.rs:68`). An Electron build published
  on the GPUI feed at a higher version would therefore install over the GPUI
  app. It would need its own rehearsal and an Electron feed at or above that
  version. Q4 asks whether to prepare it.
- **Linux:** point `VIDEORC_LINUX_DOWNLOAD_MANIFEST_OBJECT_KEY` back at the
  last Electron `release.json` and redeploy. Users run the old AppImage again;
  the data folder is shared.

## Readiness

Status today. PASS has evidence; **owed** is known work not done; **unknown**
has no evidence either way. Evidence paths are under
`~/cloud-test/reports/2026-11-23-plan-260/` unless they are repo paths.

### macOS

| #   | Gate                                                                                                                                                  | Status             | Evidence                                                                                                                                                                                | Closes it                                                 |
| --- | ----------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------ | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------- |
| M1  | Screen parity lines                                                                                                                                   | PASS               | `docs/gpui/parity.md`: 1,487 of 1,489 ticked; the 2 open (P604, P1453) are HTML-banner lines, `deferred` on Linux and Windows                                                           | A1 marks them `deferred` on macOS                         |
| M2  | OS integration lines                                                                                                                                  | PASS               | numbers.mjs: 54 of 54                                                                                                                                                                   | -                                                         |
| M3  | Crash survival (S4.M1) and crash notice (S4.M2)                                                                                                       | PASS               | `evidence/m-crash-live/` (`5a5c7a349`), `evidence/c7-app-crash-notice/`                                                                                                                 | Repeat on the candidate (C6)                              |
| M4  | Signed, notarised GPUI app (S5.1a-SIGN)                                                                                                               | PASS               | Beta 5 RESULT.md, Part 2                                                                                                                                                                | -                                                         |
| M5  | GPUI updates itself, signed (S5.2-APP)                                                                                                                | PASS               | Beta 5 RESULT.md, Parts 3 and 4 (loopback and live feed, 0.38.3 to 0.38.4)                                                                                                              | -                                                         |
| M6  | GPUI feed live on videorc.com (S5.2-FEED)                                                                                                             | PASS               | videorc-web #211 merged 2026-12-13; route serves 0.38.4                                                                                                                                 | A1 updates the checklist                                  |
| M7  | Opt-in beta (S5.4)                                                                                                                                    | PASS               | GitHub prereleases beta 1 to 5                                                                                                                                                          | A1 updates the checklist                                  |
| M8  | Videorc Camera from a signed GPUI app (M-VCAM)                                                                                                        | PASS               | owner hand test, `evidence/owner-build-380aca6c4/RESULT.md`                                                                                                                             | -                                                         |
| M9  | Videorc Camera hand-over from Electron's activation                                                                                                   | owed               | not run                                                                                                                                                                                 | C4                                                        |
| M10 | Signed bridge test, 3 cases: quit with hold free; banner added after download stays on Electron; Restart & install relaunches into GPUI (S5.2-BRIDGE) | owed               | ad hoc rehearsal 4/4 only (`s52-updater/bridge-rehearsal/`)                                                                                                                             | C3                                                        |
| M11 | Crossover in a clean macOS account, `crossover:proof` QUALIFYING RUN (S5.0-X-MAC)                                                                     | owed               | kit at `/Users/Shared/videorc-crossover/`                                                                                                                                               | **OWNER** creates the account, then C4                    |
| M12 | Data migration on a copy of a real-shaped profile                                                                                                     | owed               | fixture tests only (#2984); the owner's 12-08 report of missing Electron recordings has no root cause                                                                                   | C4 with a synthetic long-lived profile, never the owner's |
| M13 | Recordings folder crosses over                                                                                                                        | owed               | not built (see above)                                                                                                                                                                   | B1                                                        |
| M14 | Recording-studio gates on GPUI, one candidate (M-LOCAL-GATES, S5-CANDIDATE)                                                                           | owed               | `evidence/candidate-night-a4e219d2a/RESULT.md`: 41/42 plus a `smoke:rnnoise` GPUI port gap; four camera rows waived after the real-camera incident; 60-minute endurance waived for disk | C6                                                        |
| M15 | The record check skipped in the Beta 5 smoke (record and stream on the signed 0.38.4 build)                                                           | owed               | Beta 5 smoke opened Studio and About only                                                                                                                                               | C1                                                        |
| M16 | Memory leak runs                                                                                                                                      | owed (in progress) | lane G8jnb; soak harness #3080                                                                                                                                                          | C2                                                        |
| M17 | VoiceOver pass over every page (M-VOICEOVER, S0.6-mac, D13)                                                                                           | owed               | none                                                                                                                                                                                    | C5, in an owner-idle window                               |
| M18 | Owner's preview verdict, docked and floating (S2.3a)                                                                                                  | owed               | probes PASS on `f0ae06f04`                                                                                                                                                              | **OWNER**, folded into M19                                |
| M19 | A week on signed builds (S5.3-MAC)                                                                                                                    | unknown            | the owner has had Betas since 12-08; no record says the week counted                                                                                                                    | **OWNER** (Q3)                                            |
| M20 | Parity list at the candidate (S5.0-FINAL)                                                                                                             | owed               | last at `a4e219d2a` (draft #2998)                                                                                                                                                       | C6                                                        |
| M21 | Bridge version above the live GPUI feed                                                                                                               | owed               | `--bridge-version` checks V' > V only                                                                                                                                                   | B2                                                        |
| M22 | Release skill, scripts, workflows know a Mac-only bridge, GPUI Linux and Electron Windows (S5.2-RELEASE)                                              | owed               | `gpui.md` assumes a dark feed                                                                                                                                                           | B5, **OWNER** approves workflow changes                   |
| M23 | Web download default to GPUI on macOS                                                                                                                 | owed               | no setting exists                                                                                                                                                                       | B4, **OWNER** merges                                      |
| M24 | Developer ID certificate and camera profile renewed (S5-CERT; expires 2027-02-01)                                                                     | owed               | -                                                                                                                                                                                       | **OWNER** (Q6)                                            |
| M25 | Dark-feed wording ("doesn't update itself")                                                                                                           | owed               | flagged in Beta 4                                                                                                                                                                       | B7                                                        |
| M26 | Rollback rehearsal: feed off leaves a bridge and a GPUI install quiet and correct                                                                     | owed               | ad hoc 404 behaviour only                                                                                                                                                               | C3                                                        |

### Linux

| #   | Gate                                                          | Status               | Evidence                                                                                                                 | Closes it                                                  |
| --- | ------------------------------------------------------------- | -------------------- | ------------------------------------------------------------------------------------------------------------------------ | ---------------------------------------------------------- |
| L1  | Screen parity lines                                           | PASS                 | parity.md: 1,417 of 1,417                                                                                                | -                                                          |
| L2  | OS integration lines                                          | PASS                 | numbers.mjs: 35 of 35                                                                                                    | -                                                          |
| L3  | Plan 257 matrix on GPUI, Wayland and X11 (L-MATRIX)           | PASS                 | checklist L-MATRIX, `evidence/linux-lmatrix-ogre/`                                                                       | Repeat on the candidate (C6)                               |
| L4  | Crash survival on Linux (L-CRASH-LIVE, R5)                    | PASS                 | `evidence/linux-crash-live/README.md` (`4b963b1a5`, debug build)                                                         | Repeat on the release AppImage (C6)                        |
| L5  | Crossover from Electron's data (S5.0-X-LINUX)                 | PASS                 | 31/31 Wayland and X11 with rollback, `380aca6c4` and candidate `a4e219d2a`                                               | Repeat on the candidate (C6)                               |
| L6  | Linux gate on a candidate (S5-CANDIDATE-LINUX)                | PASS (old candidate) | `a4e219d2a`, Warchief lab; some rows lab-limited `n/a`                                                                   | C6 at the new candidate                                    |
| L7  | Text and screen reader (S0.5-linux, S0.6-linux)               | PASS                 | queues.md lines 2425-2426                                                                                                | -                                                          |
| L8  | GPUI AppImage built in CI (S5.1c)                             | PASS                 | Beta 5 run 49311873371                                                                                                   | -                                                          |
| L9  | Owner's look at the Wayland chrome (S0.4-linux)               | owed                 | `evidence/s0-4-linux-chrome/`                                                                                            | **OWNER**, 5 minutes                                       |
| L10 | Cloud once on Linux (L-CLOUD)                                 | owed                 | waits for Q102/Q103                                                                                                      | **OWNER** sign-in on ogre, or Q7 moves it after the switch |
| L11 | Linux "update path": AppImage download swap, changelog notice | owed                 | notice code exists; no GPUI Linux entry was ever published; validator and manifest scripts unproven with a GPUI AppImage | B6, B5                                                     |
| L12 | Recordings folder crosses over                                | owed                 | same gap as M13                                                                                                          | B1                                                         |
| L13 | HTML-banner users on Linux (R3 cannot hold a download)        | owed                 | -                                                                                                                        | Q5                                                         |
| L14 | A week on signed builds (S5.3-LINUX)                          | owed                 | -                                                                                                                        | Q3 (nightly runs instead)                                  |
| L15 | Memory leak runs on Linux                                     | unknown              | G8jnb runs on the Mac                                                                                                    | C2                                                         |
| L16 | Web download default to GPUI on Linux                         | owed                 | Linux manifest key today points at Electron                                                                              | B4, **OWNER**                                              |

**Counts:** macOS 8 PASS, 17 owed, 1 unknown (26). Linux 8 PASS, 7 owed,
1 unknown (16). Together 16 PASS, 24 owed, 2 unknown.

## Top blockers

1. **Signed bridge proof** (M10, M11, M9, M12): the three hold cases and the
   clean-account crossover on signed builds. Needs the owner's clean macOS
   account once.
2. **The recordings folder does not cross over** (M13, L12): a silent change
   of where takes go for anyone with a custom folder.
3. **One candidate commit through every gate** (M14, M15, M16, M20, L3 to L6):
   the Mac gate bundle has never passed whole on one build, the Beta 5 smoke
   recorded nothing, and the leak runs are still going.
4. **Release tooling and web do not know this split yet** (M21 to M23, L11,
   L16): the order for a live GPUI feed, Mac-only bridges, the GPUI Linux
   download and the download default.
5. **The Developer ID certificate expires on 2027-02-01** (M24), seven weeks
   from now, together with VoiceOver (M17) as the D13 bar for the bridge.

## Slices

Cut in the `cut-it` shape: each slice is one PR or one run, leaves main green,
and has a check that proves it. Phases A and B can run in parallel; C needs B1
to B3 merged; D is the owner's.

### Phase A: paperwork

**A1. Plan 260 and the trackers follow the split.**
Amend plan 260 (D17 R1, Phase 5, Phase 6) for the Mac and Linux switch with
Windows deferred, mark P604 and P1453 `deferred` on macOS in
`docs/gpui/parity.md` (R3), and tick S5.2-FEED and S5.4 in
`progress/checklist.json` with the Beta 5 evidence.
_Done when:_ `node scripts/gpui-parity.mjs check` passes,
`numbers.mjs --dry` no longer lists S5.2-FEED or S5.4 as open.
Risk: low. Route: Implementation, Composer 2.5 or Opus. Needs Q1 first.

### Phase B: build what is missing

**B1. The recordings folder crosses over.**
Electron writes its chosen folder to the backend key `videorc.recordingsFolder`
on launch and whenever it changes (every Electron build, so the Linux Alpha
and the Mac bridge both carry it). The GPUI app says so in Output when the
stored folder is missing, as it already does for a vanished folder.
_Done when:_ a unit test covers the write; `crossover:proof` and
`rehearse-gpui-linux-crossover` gain a custom-folder step that passes; a take
in the GPUI app lands in the folder chosen in Electron.
Risk: medium (recording output path). Route: Diagnose/Implementation, fit 9,
Opus; review by Neon.

**B2. The bridge version is checked against the live GPUI feed.**
A release step reads `latest-mac.yml` from `/api/updates/gpui/` and refuses a
bridge V at or below it.
_Done when:_ a test with a fake feed at 0.38.4 refuses V=0.38.4 and accepts
0.39.0.
Risk: low. Route: Implementation, fit 8.

**B3. Every macOS Electron release after the switch is a bridge build.**
The release scripts refuse a macOS Electron release without the marker once a
flag (the bridge V) is recorded.
_Done when:_ the macOS release validator fails a build without
`Contents/Resources/bridge-to-gpui` after V.
Risk: low. Route: Implementation, fit 8. **OWNER** approves if a workflow
changes.

**B4. videorc-web: download default per platform.**
A per-platform app setting (macOS and Linux GPUI, Windows Electron), the
previous Electron downloads kept for one cycle, the beta card retired, docs
updated.
_Done when:_ tests cover each platform's default and the previous-version
link; Vercel preview green; production unchanged until the owner flips the
setting.
Risk: medium (production web). Route: Implementation, Opus. **OWNER** merges
and sets the environment.

**B5. The release skill and runbook learn the split (S5.2-RELEASE).**
`gpui.md` "The order" rewritten for a live feed (bridge V first, V' is the
switch), a Linux GPUI section (candidate, waiver record, manifest, changelog
entry), Windows unchanged; a check that Windows Electron's What's New skips
entries without `windows`.
_Done when:_ the docs PR passes `pnpm format:check`; the What's New check has
a test.
Risk: medium (shipping surface). Route: Release, Opus. **OWNER** approves each
workflow change.

**B6. A GPUI AppImage goes through the Linux release scripts.**
`validate-linux-release-artifact.mjs`, `generate-linux-alpha-manifest.mjs` and
`upload-linux-alpha-release.mjs --fake-target` on the Beta 5 AppImage, fixed
where they assume Electron's layout; or `release-linux-alpha.yml` builds the
GPUI AppImage (owner's choice, Q8).
_Done when:_ a fake-target publish of a GPUI AppImage produces a valid
`release.json` that videorc-web's Linux checks accept.
Risk: low to medium. Route: Implementation, Neon (wide read) or Opus.

**B7. The dark-feed wording.**
A 404 from the GPUI feed reads as "no update right now", not "This build
doesn't update itself".
_Done when:_ `videorc-updater` tests cover the 404 copy.
Risk: low. Route: Implementation, fit 7.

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
signed GPUI build above it, on a loopback feed, in a clean macOS account: the
three hold cases, then the feed turned to 404 with one bridge not yet swapped
and one GPUI install.
_Done when:_ all three cases and both 404 cases behave as written in
`videorc-bridge-squirrel-late-hold` and this plan's Rollback section.
Risk: high (the hand-over). Route: Release, Opus. Needs the **OWNER**'s clean
account.

**C4. Clean-account crossover on a real-shaped profile (S5.0-X-MAC).**
`crossover:proof` with a synthetic long-lived profile (thousands of Library
rows, a custom recordings folder, scenes, image banners and one HTML banner,
Videorc Camera activated by Electron, a test account signed in). Never the
owner's profile.
_Done when:_ the report says `QUALIFYING RUN`, the camera works without a new
approval, the folder and the HTML-banner hold behave as B1 and R3 say.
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

### Phase D: release (OWNER)

**D1.** Renew the Developer ID certificate and the Videorc Camera profile.
**D2.** Version PR: V (bridge) and its changelog entry; later V' and its
entries (B5's rules).
**D3.** Publish the bridge V on Electron's feed (B2 passes). Wait as long as
wanted: nothing moves.
**D4.** Publish GPUI V' on `updates/gpui/macos/` and as the Mac download
(B4's setting): the Mac switch.
**D5.** Publish the GPUI AppImage V' as the Linux download with its waiver
record and the `-alpha.1` entry: the Linux switch.
**D6.** Verify both, write the release records, keep the previous Electron
downloads for one cycle, then announce.

### Size

About 14 agent slices (A1, B1 to B7, C1 to C6), roughly 6 to 9 lane-days
with two lanes, plus one quiet night, plus the owner's steps (clean account,
certificate, verdicts, the week if kept, D1 to D6). With S5.3 counted from the
betas already in use, the Mac switch could be ready in about two weeks; Linux
follows the same candidate.

## Owner questions

| #   | Question                                                                                                  | Options                                                                                                     | Recommended                                                               |
| --- | --------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------- |
| Q1  | Switch Mac and Linux now and keep Windows on Electron, replacing R1's "one release for all three"?        | Yes, split / Wait for Windows                                                                               | **Yes, split** (you asked for it on 12-03 and 12-14; A1 writes it down)   |
| Q2  | Version numbers for the switch?                                                                           | Bridge 0.39.0, GPUI 0.39.1 / Bridge 0.38.5, GPUI 0.38.6                                                     | **0.39.0 and 0.39.1** (a new line marks the switch)                       |
| Q3  | Does the week on signed builds (S5.3) count from the betas you have used since 12-08?                     | Yes for Mac, nightly runs for Linux / A fresh week on the candidate                                         | **Yes, plus nightly runs on Linux**                                       |
| Q4  | Rollback for Mac users already on GPUI?                                                                   | Feed off + previous Electron download / Also build and rehearse a reverse bridge                            | **Feed off + previous download**; reverse bridge only if C3 finds trouble |
| Q5  | Linux users with HTML banners lose them on the new AppImage (R3 can't hold a download). How to handle it? | Keep the Electron AppImage as "previous version" with a note / Hold the Linux switch until the page host    | **Keep it as previous version with a note**                               |
| Q6  | Renew the Developer ID certificate before the bridge?                                                     | Renew now / Renew in January                                                                                | **Renew now**: it expires 2027-02-01 and the one-cycle rollback needs it  |
| Q7  | Cloud once on Linux (L-CLOUD)?                                                                            | Move it after the switch / Sign in on ogre first                                                            | **After the switch**: cloud is shared backend code proven on Mac          |
| Q8  | Linux GPUI candidates: which workflow?                                                                    | Teach `release-linux-alpha.yml` the GPUI AppImage / Keep `gpui-linux-appimage.yml` plus a manual store step | **Teach `release-linux-alpha.yml`** so the waiver path stays one path     |

## STOP conditions

- A signed bridge case (C3) installs GPUI while an HTML banner is present, or
  stays on Electron with the hold free: stop before any release step.
- A crossover (C4) loses a setting, sign-in, recording or the folder: stop.
- The bridge V would be at or below the live GPUI feed's version: stop.
- Any step would edit Electron's Windows feed or the Windows web state: stop.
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
- Evidence: `~/cloud-test/reports/2026-11-23-plan-260/evidence/`
  (`beta5-88c0777bb`, `candidate-night-a4e219d2a`, `m-crash-live`,
  `linux-crash-live`), `briefs/shift-1203/mac-linux-switch-path-result.md`,
  `progress/checklist.json`, `progress/numbers.mjs`.
