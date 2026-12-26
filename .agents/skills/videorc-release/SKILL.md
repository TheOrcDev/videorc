---
name: videorc-release
description: Execute Videorc desktop releases when the user says "release new version", "ship an update", or asks to cut or publish a release. Coordinates signed macOS Beta and Windows Alpha builds, acceptance, storage publication, updater verification, and release records. Defaults to both platforms; supports explicitly scoped platform-only releases.
---

## Resumable controller (Plan 066)

Before a release, inspect the repository variable `VIDEORC_RELEASE_CONTROLLER_ENABLED`. If true, use `docs/release-coordinator-runbook.md` as the technical release path: one preparation PR with both exact changelog entries, one frozen source, Windows watcher and maintained local macOS build in parallel. Use `release:status/watch/resume/accept/verify:production/announce/record`; do not call legacy direct upload/sync/Discord commands. The authorized agent's `gh` session may approve eligible Windows environment deployments after deterministic checks. Keep real physical acceptance and the existing owner waiver policy unchanged. Never repeat signing after an ambiguous result. Publication recovery resumes the existing durable generation. Announcements require exact production receipts and explicit sending authorization.

If the variable is absent or false, follow the legacy instructions below. Provisioning and enabling the controller are separate rollout work; do not silently enable it during an ordinary release. The new controller is not ready merely because a config plan prints successfully. Preserve D3's maintained special path and quiescence requirement.

# Videorc release

Ship one new numeric desktop version on the supported tracks:

- macOS arm64 Beta: `<version>-beta.<N>`;
- Windows 11 x64 Alpha: `<version>-alpha.1` (Electron, the public Windows app);
- GPUI Windows 11 x64 Beta: `<version>-beta.<N>`, the first being
  `0.39.7-beta.1`, being prepared and not public until the owner publishes it.
  See `.claude/skills/videorc-release/gpui.md`, "Windows (gaps B1)".
- Linux x64 Alpha candidate: the same `<version>-alpha.1` (public download
  still owed; announce only when that download is public).

Target macOS and Windows unless the user explicitly requests a platform-only
release. Do not silently skip Windows because macOS can be released locally.
Dispatch Linux in parallel with the macOS build and Windows candidate as soon
as the version PR is on `main`; it is not required for coordinated-release
completion.

## Start here: "release new version"

This is an execution request, not just a request for a plan. Work through the
checkpoints below until the requested platforms are live and verified, or an
explicit human gate blocks further progress. A request to explain, review, or
edit this process authorizes only that work: do not bump versions, load secrets,
dispatch release workflows, publish, or announce a release for such a request.

1. Read repository instructions and inspect the checkout before editing. Fetch
   current `main`; use a clean release branch/worktree from it. Preserve unrelated
   work. Never build a release from whichever feature branch happens to be open.
2. Read the runbooks below. Check current package/changelog/release records,
   selected platforms' public feeds, pending origin-sync records, and in-flight
   release workflows. Do not treat an unreachable feed as proof of a first release.
3. If a release is already prepared or partially published, reconcile its exact
   identity and resume it using "Resume and handoff" below. If it is unclear
   whether the user wants that release or a different one, ask before changing
   versions or publishing a second candidate.
4. For a genuinely new release with no requested version, increment the patch
   component of the highest numeric version in current `main` or the selected
   platforms' published releases. Default to `beta.1` and `alpha.1`. Honor an
   explicit version/Beta number only if it satisfies the versioning rules. Do
   not choose a major/minor bump from a guess about the intended product scope.
5. Announce the proposed version, platforms, and release mode in a short update.
   Verify the prerequisites and named owners below; ask only for missing choices,
   access, or human actions that are actually needed. Never ask for secrets in chat.
6. Check the candidate's required CI and local release evidence. A merge, a prior
   version's passing tests, or a playable MP4 is not proof that this candidate
   passed. Surface failed, missing, or skipped required gates before publication.

Before acting, read these sources of truth in full:

- `docs/releases/release-runbook.md` for macOS, shared versioning, Linux
  Alpha candidate notes, and rollback;
- `docs/releases/windows-alpha-runbook.md` for Windows signing, candidate,
  physical acceptance, pilot, public promotion, and rollback.

Keep this skill as the executable coordinator. Do not weaken or duplicate the
runbooks' detailed gates. Commands below are templates: resolve every placeholder
from verified release state before executing them. Use the maintained scripts,
not hand-written signing, upload, manifest-edit, or promotion replacements.

## Execution checkpoints

Do not advance a platform past a checkpoint without its evidence. The numbered
sections below contain the commands; the runbooks define their detailed gates.

For macOS-only, run sections 1–2 and the macOS parts of section 6; skip Windows
and Linux workflows, approvals, and prerequisites. For Windows-only, prepare
the version and Alpha entry, then run sections 3–4 and 6 without a macOS
build/upload or Beta entry. Linux (section 5) must be dispatched in parallel with Windows
as soon as the version PR is on `main`. It is not required for
coordinated-release completion. Do not block a
platform-only request on the other platform's credentials.

| Checkpoint              | AI action                                                               | Required result / human boundary                                                                                                                                                 |
| ----------------------- | ----------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Prepare                 | Select version, write accurate changelog, validate, open release PR     | Reviewed changes on protected `main`; exact source SHA recorded. For a version-only PR wait for JS + review, not Windows/Linux/macOS-Rust heavy gates. Do not bypass protection. |
| macOS build (§2)        | Run the local keychain build and artifact validation                    | Signed, notarized, stapled app plus validated download and updater artifacts.                                                                                                    |
| macOS acceptance (§2)   | Run applicable release, installed-app, device, and provider gates       | Recorded PASS. Human supplies physical access and OS permission grants; synthetic checks do not replace them.                                                                    |
| macOS publish (§2)      | Preflight storage, upload, follow download/update redirects             | Exact version/checksums verified in production; mirror result recorded.                                                                                                          |
| Windows candidate (§3)  | Dispatch the protected-main candidate workflow and monitor both jobs    | Exact immutable signed candidate identity. Wait for protected-environment approval.                                                                                              |
| Windows acceptance (§4) | Coordinate physical acceptance, pilot update, and committed PASS record | Exact-candidate evidence, or the separately defined owner-written waiver route. Never fabricate either.                                                                          |
| Windows publish (§4)    | Dispatch public promotion of the same bytes, then production checks     | Verified installer/feed/blockmap and visible acceptance status before enabling public web state.                                                                                 |
| Linux candidate (§5)    | Dispatch the private Linux Alpha candidate workflow                     | Stored candidate identity only. Public download is still owed; never describe a private AppImage as shipped.                                                                     |
| Finish (§6)             | Record outcomes and announce each publicly live platform                | Production evidence, remaining blockers, and next action; never describe a private candidate as shipped.                                                                         |

For macOS, distinguish ordinary Beta publication from the one-time D3 exact
promotion using the runbook's "Publication policy" section and current D3 state.
Do not launch the D3 ceremony merely because the user asked for a release, or
use the ordinary path to evade an `accepted` sealed-candidate state. The D3
exception does not waive ordinary release/device/provider gates.

## Stop and escalation rules

- A failed required gate stops publication for the affected platform. Inspect
  the error and preserve evidence; do not lower thresholds, ignore an audit,
  enable changelog/acceptance skip switches, bypass TLS, or use an admin merge
  to continue. If a fix requires product/dependency changes, report it and obtain
  direction; accepted candidate bytes must not be patched in place.
- Missing credentials, named owners, physical evidence, OS grants, or protected
  approval are human gates. Report the exact missing input and the next command
  that can run after it arrives. Continue an independently eligible platform;
  do not silently drop the blocked one or claim overall completion.
- For a transient transport error, retry read-only verification once. Retry an
  upload/promotion only under the runbook's exact-identity/idempotency rules,
  after inspecting remote state. A repeated failure or uncertain partial write
  requires an owner handoff, not blind redispatch or deleting remote objects.
- Check the actual configured storage origins and production primary. Neon is
  the target, not proof that cutover has happened. Do not migrate storage, switch
  the primary, or enable mirror-only emergency publication as part of a routine
  release without the explicit owner decision required by the runbook.
- Keep credential values, bearer/presigned URLs, raw recordings, and private
  acceptance evidence out of tool output, Git, PRs, and the final response.

## Resume and handoff

Maintain the sanitized release note at `docs/releases/<version>.md` as checkpoints
finish or block. Record requested platforms, release IDs, each source SHA,
workflow run URLs, candidate hashes, acceptance record URL/status, completed
gates, public verification, pending storage mirrors, announcement status, and
the exact next action. Keep raw evidence in private release storage.
Keep pending documentation edits separate from the frozen, clean artifact
checkout. Do not advance protected `main` with checkpoint commits while a
workflow or exact-promotion stage requires it to remain unchanged.

On resume, read that record and reconcile it with workflow and remote artifact
state before taking any write action. Reverify completed public steps instead
of rebuilding, reuploading, redispatching, or reannouncing them. A receipt or a
successful command alone does not replace production verification. Never move a
mutable latest pointer backward to finish an older release after a newer one.

Final response: one short line per platform with version, `live`, `candidate`,
`blocked`, or `not requested`, plus acceptance status (`PASS` or `waived` for
Windows), evidence link, and any remaining human action. Disclose pending mirror
sync even when the primary is live. Use "complete" only under the contract below.

## Completion contract

- Prepare both release IDs from one strictly higher three-part numeric package
  version. Record the exact macOS source commit and the later Windows candidate
  source commit separately. If a rejected Windows candidate must roll forward
  after macOS is live, allow the platform versions to diverge rather than
  republishing macOS merely for version parity.
- Publish and verify the macOS Beta independently of the Windows Alpha gates.
- Build Windows only from current protected `main`; never release a PR artifact,
  locally signed substitute, or rebuilt post-acceptance installer.
- Call the coordinated release complete only after macOS is live and verified
  and the exact Windows candidate has completed the physical acceptance/pilot
  route (or the runbook's owner-waiver route), public promotion, and production
  smoke. Report a waiver as `waived`, never as a physical acceptance PASS. For
  an explicitly platform-only request, complete only that requested track.
- If an external Windows gate cannot be completed, preserve the candidate and
  report the release as partial with the exact missing gate. Never describe a
  private candidate or pilot pointer as a public Windows release.
- Keep the web Windows state `disabled` until public promotion and production
  smoke succeed. Never change macOS availability while gating Windows.

## Prerequisites

### Shared

- Use a clean checkout based on current protected `main`.
- Confirm GitHub access can dispatch and inspect Actions workflows.
- Confirm storage credentials are scoped as documented (R2 per platform
  prefix; Neon and Hetzner per dedicated release-only project). Never
  run the local macOS upload concurrently with Windows public promotion because
  both may update the merged global changelog. A pending Windows Alpha changelog
  entry on `main` does not block macOS uploads: each uploader only introduces
  entries for its own platform, and logs the ones it withholds.
- Name release, Windows acceptance, support, and rollback owners before starting.

### macOS

- Load `APPLE_ID` and `APPLE_APP_SPECIFIC_PASSWORD` from
  `~/.videorc-release.env`.
- Load the allow-listed X OAuth consumer key and secret required by the packaged
  backend from the same file. Do not reintroduce the paused YouTube OAuth secret
  unless the runbook explicitly restores that requirement.
- Verify the Developer ID identity `Uros Miric (C2PA37RB58)` is available in the
  keychain, or provide the documented `CSC_LINK` alternative.
- Load `VIDEORC_MACOS_PROFILE_APP` from `~/.videorc-release.env` (plan 214,
  Videorc Camera, the one profile; see the section below). If the file still
  has `VIDEORC_MACOS_PROFILE_CAMERA`, remove that line: the preflight fails on it.
- Load `VIDEORC_RELEASE_UPLOAD_NEON_S3_*`, `VIDEORC_RELEASE_UPLOAD_HETZNER_S3_*`
  and `VIDEORC_DOWNLOAD_STORAGE_PRIMARY` from `~/.videorc-release.env`
  (whichever origins are still configured). The upload publishes to **every
  configured** storage origin, mirrors first, primary last. Target: Neon is the
  single origin; Hetzner and R2 stay read-only until the soak ends, and
  `VIDEORC_DOWNLOAD_STORAGE_PRIMARY=hetzner` in videorc-web is the rollback.
- Only while R2 is still an origin: load `VIDEORC_DOWNLOAD_S3_*` from
  `~/projects/videorcweb/.env` and normalize the upload endpoint to the
  bucket-less R2 account host. A Neon-only setup needs no R2 env.
- Every Neon release credential needs both `storage:read` and `storage:write`;
  a write-only key gets 403 on the uploader's HEAD/GET checks.
- Read "Storage origins" in the release runbook: a blocked mirror degrades the
  release and leaves a pending record to replay with
  `pnpm release:sync:origins -- --pending`; a blocked primary stops it unless
  `VIDEORC_RELEASE_ALLOW_MIRROR_ONLY=1`.

### Windows

- Verify the protected `windows-alpha-release` environment, required reviewers,
  protected-main deployment rule, GitHub OIDC federation, Azure Trusted Signing
  publisher/profile values, and least-privilege candidate/promotion storage
  credentials (including the `VIDEORC_RELEASE_UPLOAD_NEON_S3_*` origin) are
  configured.
- For the physical acceptance route, verify a named operator has clean physical
  Windows 11 x64 hardware, private candidate-read access, a release secret
  channel, and the acceptance template. An owner-waiver route instead requires
  the owner's committed exact-candidate record described in section 4.
- Verify the web pilot bearer secret and the disabled/pilot/public release-state
  values are ready. Do not place Windows signing or storage credentials in a
  local release env file.

## 1. Freeze the numeric version and macOS source

1. Bump `apps/desktop/package.json` to a strictly higher numeric version.
2. Choose the macOS Beta number and derive `<version>-beta.<N>`.
3. Derive the Windows release ID as exactly `<version>-alpha.1`. A correction
   requires another numeric version bump; never issue same-version `alpha.2`.
4. When macOS is requested, write `changelog/<version>-beta.<N>.md` with
   `channel: beta` and `platforms: [macos]`. For Windows-only, write the Alpha
   entry from section 3 instead.
5. Run `pnpm changelog:check`, commit the version and requested platform entry,
   push through a reviewed PR, and merge to protected `main`. A PR that only
   changes `apps/desktop/package.json` (version field), `changelog/*.md`, and
   `docs/releases/*.md` is `version-release`: wait for JS and review. Do not
   wait for Windows source gates, the Windows installer artifact, Linux Rust,
   hosted macOS Rust, or Windows startup incident diagnostics. See
   `docs/releases/release-runbook.md` "Faster coordinated release".

Record the full lowercase 40-character source commit for the requested platform.
For a coordinated release, this is the macOS source; record the later Windows
candidate source separately. The Windows Alpha changelog entry may be added
before or after the macOS upload:
`release:upload:macos` withholds Windows-only entries that are not public yet,
so a held Windows release is never disclosed by a macOS upload. Confirm the
`withholding <releaseId>` line in the upload log.

## 2. Publish and verify macOS Beta

Follow `docs/releases/release-runbook.md`. For the established local keychain
path, load release secrets, set `APPLE_TEAM_ID=C2PA37RB58`, set the exact Beta
number, and normalize every origin endpoint to its host-only form before running:

```sh
pnpm ffmpeg:status:macos
pnpm package:backend:macos && pnpm ffmpeg:build:macos && pnpm libsrt:build:macos \
  && pnpm package:preflight:macos \
  && node scripts/dist-desktop-macos-release.mjs \
  && pnpm release:manifest:macos \
  && pnpm release:validate:macos
```

`node scripts/dist-desktop-macos-release.mjs` runs `pnpm --filter @videorc/desktop dist:release:bridge`
from `0.39.0` on (and plain `dist:release` below `0.39.0`), matching `release:validate:macos`
which requires the GPUI bridge marker at or above `0.39.0` and refuses it below `0.39.0`.

`pnpm ffmpeg:status:macos` is read-only. Keep `vendor/ffmpeg/current`,
`vendor/ffmpeg/_src`, and `target/` on this Mac between releases so the FFmpeg
compile is skipped when the pin and capture-clock patch are unchanged. Do not
set `FFMPEG_REBUILD=1` unless those changed. Start this local build as soon as
the version PR is on `main`; do not wait for Windows or Linux workflows.

This local path intentionally bypasses `release:preflight:macos`, whose
`CSC_LINK` requirement does not apply to the keychain identity. Do not bypass
artifact validation, signing, notarization, stapling, changelog, or upload
preflight behavior: `release:upload:preflight:macos` runs the live GPUI feed
bridge-version check (`https://www.videorc.com/api/updates/gpui/latest-mac.yml`)
from `0.39.0` on right before publish (refusing a bridge version at or below the
live GPUI version, and passing with a note on HTTP 404 during a feed-off rollback).

Complete the macOS clean-machine acceptance template, required real-device
screen/camera/microphone gates, installed-app checks, and strict provider
readiness with an overall `PASS`. Only then publish:

```sh
pnpm release:upload:preflight:macos && pnpm release:upload:macos
```

Follow the redirects and verify:

```sh
curl -sL https://www.videorc.com/api/updates/latest-mac.yml | head
curl -s -o /dev/null -w '%{http_code}\n' -L \
  https://www.videorc.com/api/updates/Videorc-<version>-mac-arm64.zip
```

Then check that both websites serve the same updates. The app updates from
`www.videorc.app` and falls back to `www.videorc.com`, and every install up to
0.39.13 asks only `www.videorc.com`, so both must keep serving the feed:

```sh
pnpm release:check:update-hosts
```

Right after a publish, wait a minute first: the redirects are cached for 60 s.

Also verify the signed-in macOS download page shows the exact new version and
checksum. The stable manifest must remain
`releases/macos/latest/release.json`; never pin the web environment to one
versioned object.

## 3. Build the private Windows Alpha candidate

For a coordinated release, dispatch the Windows candidate as soon as the
version PR is on protected `main`. Do not wait for the macOS build or upload.
For Windows-only, start here after version preparation; macOS is not a dependency.
Reuse the already prepared version/Alpha entry rather than bumping twice:

1. Add `changelog/<version>-alpha.1.md` with `channel: alpha` and
   `platforms: [windows]` on top of current `main`.
2. State only Windows capabilities that the acceptance plan can prove. Keep
   internal gate details out of the public entry.
3. Run `pnpm changelog:check`, push through a reviewed PR, and merge to protected
   `main` without changing the numeric package version.
4. Record this new full lowercase 40-character Windows candidate source commit.

From the current protected-main Windows source commit, dispatch the exact release
ID:

```sh
gh workflow run release-windows-alpha.yml --ref main \
  -f release_id=<version>-alpha.1
```

Watch with `gh run watch` or `gh run view --json status,conclusion` every
couple of minutes. Do not idle ten minutes between observations. Wait for both
trust-separated jobs. The unprivileged job builds and hashes the
unsigned handoff; only the protected OIDC job may sign, validate, and upload the
immutable private candidate. Record the workflow URL, release ID, source commit,
installer SHA-256, exact publisher, and candidate prefix.

Any stale-main, signing, timestamp, publisher, manifest, feed, checksum, or
immutable-object failure blocks the release. A transient retry may reuse the
same release ID only when the source commit and all candidate bytes are
unchanged. Any source or candidate correction must remove the abandoned,
unpublished Windows changelog entry from current `main`, bump the numeric
package version, add the replacement `<new-version>-alpha.1` entry, and begin a
new candidate. Keep the already-published macOS release; do not republish it
merely to restore version parity. Never mutate or bless failed bytes.

If the rejected candidate reached pilot, keep the web state `disabled`, rotate
the pilot bearer token immediately, and use the named release-owner rollback
procedure to restore the last accepted pilot pointer only when that recovery is
supported and verified. Otherwise, including the first pilot, leave the rejected
immutable objects preserved but make the pilot route inaccessible until a
replacement is authorized.

If an out-of-order upload already exposed the abandoned Windows changelog entry,
stop and treat it as a content incident. The normal macOS and Windows uploaders
merge remote entries additively, so deleting the file from Git does not retract
the published entry. Preserve the current object/version, use a release-owner
approved full-document recovery path to replace `changelog/changelog.json`, and
verify the website and installed-app changelog before continuing. Never use an
ad-hoc unvalidated object edit or the changelog skip escape as a purge mechanism.

## 4. Accept and promote Windows

Follow every command and evidence rule in
`docs/releases/windows-alpha-runbook.md`:

Open the owner-waiver or physical-acceptance record PR as soon as the exact
candidate identity exists. Do not wait for macOS upload or the other
platform's promote job. A PR that only adds `docs/acceptance/windows-alpha/*.json`
or `docs/releases/*.md` is `docs-record` and skips heavy CI.

The default is the physical acceptance and pilot route below. The runbook also
allows an owner-waiver route: read "Owner waiver instead of a PASS record" and
`docs/acceptance/windows-alpha-acceptance-record.md` before using it. Only the
release owner may write and commit that exact-candidate waiver. The AI must not
author it, infer it from "release new version", or turn a failing test into a
waiver. Once the owner's record is on protected `main`, verify its identity and
commit-pinned URL, use the public-promotion command below, and run the production
smoke. Preserve `acceptanceStatus: waived` on download surfaces and in reporting.
The waiver does not bypass signing, hashes, protected approvals, or production
verification. Without PASS evidence or an owner-committed waiver, stop Windows
before public promotion and report the missing gate.

1. Download and verify the exact private candidate on clean physical Windows 11
   x64 hardware.
2. Strip all storage, signing, and Azure authority before launching candidate
   code.
3. Run installed-app acceptance with the expected executable hash and complete
   every required install, sign-in, capture, recording, GPU, process-cleanup,
   Defender, signature, timestamp, updater, and uninstall row.
4. Promote the exact identity to the isolated pilot lane:

   ```sh
   gh workflow run promote-windows-alpha.yml --ref main \
     -f release_id=<releaseId> \
     -f source_commit=<40-character-source-commit> \
     -f installer_sha256=<64-character-installer-sha256> \
     -f stage=pilot
   ```

5. Verify the authenticated account download and bearer-protected pilot updater
   round trip. Clear the pilot token from the operator environment afterward.
6. Commit the strict sanitized PASS record at
   `docs/acceptance/windows-alpha/<releaseId>.json`. Use a commit-pinned GitHub
   URL; never publish private evidence.
7. Promote the same candidate identity to public:

   ```sh
   gh workflow run promote-windows-alpha.yml --ref main \
     -f release_id=<releaseId> \
     -f source_commit=<40-character-source-commit> \
     -f installer_sha256=<64-character-installer-sha256> \
     -f stage=public \
     -f acceptance_record_url=<commit-pinned-github-record-url>
   ```

Never rebuild between acceptance and either promotion. Never substitute CI,
VM-only, file-size, branch URL, or mutable-tag evidence for the exact physical
record.

## 5. Store the Linux Alpha candidate

Linux is a third, candidate-only Alpha track. It is not required for a
coordinated macOS+Windows completion. Follow the Linux section in
`docs/releases/release-runbook.md` and `docs/distribution.md`. Public
download, `promote-linux-alpha.yml`, and the videorc-web button are still
owed; never treat a private candidate as shipped.

1. Reuse the prepared `<version>-alpha.1` changelog entry (include `linux`
   in `platforms`) rather than bumping the numeric version again.
2. From current protected `main`, dispatch immediately after the version PR
   merges (in parallel with the macOS build and the Windows candidate; pass
   `-f app=electron` or `-f app=gpui` explicitly because `app` is required):

   ```sh
   gh workflow run release-linux-alpha.yml --ref main \
     -f release_id=<version>-alpha.1 \
     -f app=<electron|gpui>
   ```

3. Record the workflow URL, AppImage SHA-256, candidate prefix, and any
   owner waiver. Keep the candidate private.

From the switch (`0.39.1-alpha.1`, plan 262) on, Linux releases dispatch
`-f app=gpui` and publish as `gpui.md`, "The Linux switch", describes. The
previous-version link is the already public Electron `0.37.1-alpha.1`, so the
switch needs no new `app=electron` build.

When the Linux download is actually public, preview then send its Discord
announcement (see section 6). Hold that post until then. Never print
`VIDEORC_DISCORD_RELEASE_WEBHOOK`.

## 6. Verify the coordinated production release

- Verify the signed-in Windows download returns the accepted installer and
  visible SHA-256.
- Verify the Windows public `latest.yml`, installer, and blockmap resolve through
  the production updater route and update the prior accepted Alpha.
- Recheck the Windows Authenticode publisher, valid status, timestamp, and
  downloaded SHA-256.
- Verify the macOS DMG, checksum, `latest-mac.yml`, zip, and blockmap still point
  to the macOS release prepared above.
- Authorize the web Windows `public` state only after those checks pass, deploy,
  and rerun the two-platform smoke matrix.
- Update `docs/releases/<version>.md` with both platform outcomes, workflow and
  evidence links, rollback status, and any explicitly incomplete external gate.
- Render/send announcements from the exact platform changelog entry only after
  that platform is publicly live. Preview with
  `pnpm release:notify:discord <releaseId> --dry-run`, then send with
  `pnpm release:notify:discord <releaseId>`. Hold the Windows post until
  public promotion. Hold the Linux post until its download is public. If one
  Alpha entry names both Windows and Linux, send that post only when every
  named platform is publicly live. Never print
  `VIDEORC_DISCORD_RELEASE_WEBHOOK`.

## Videorc Camera (plan 214)

- **Secret:** `VIDEORC_MACOS_PROFILE_APP`, the one Developer ID provisioning
  profile, for the app (base64 in GitHub, base64 or a path in
  `~/.videorc-release.env`; the owner's copy is
  `~/.videorc-signing/videorc-app.provisionprofile`). The extension embeds no
  profile (spike P0a). `release:preflight:macos` fails without it, and fails
  on the retired `VIDEORC_MACOS_PROFILE_CAMERA` when it is still set.
- **Renewal:** the profile embeds the Developer ID Application certificate,
  which expires 2027-02-01; renewing the certificate (`CSC_LINK`, the keychain
  identity) means regenerating the profile too, or the packaging hook stops
  with "does not embed the Developer ID Application certificate signing this
  build". The recipe (a development-signed `xcodebuild archive` with
  `-allowProvisioningUpdates -allowProvisioningDeviceRegistration`, then
  `xcodebuild -exportArchive` with method `developer-id`, which creates the
  profile) is in `docs/releases/macos-signing.md`, "Renewal". The hook also
  warns 30 days before the profile's own date and refuses an expired one.
  Plan 262 (owner Q6): renewed after the macOS switch, before 2027-02-01; on
  2027-01-15, if it is not done, stop and raise it with the owner before any
  other release step (`gpui.md`, "Certificate renewal").
- **Approval:** the user approves the extension in System Settings → General
  → Login Items & Extensions → Camera Extensions (macOS 15 to 26); an update
  replaces it without re-approval or a reboot.
- **The validator's lines:** `release:validate:macos` adds the
  `Videorc Camera extension ...` checks (bundle identifier, package type SYSX,
  mach service, usage description, signature, exactly sandbox + app group,
  embeds no profile), `app embedded profile (Videorc Camera)`,
  `one embedded profile, in the app only`,
  `system extension entitlements (app)`, and one
  `inherit entitlements only (...)` line per other executable (bare tools,
  helpers, crashpad, ShipIt). A build log that says `Videorc Camera skipped`
  is not a release.
- **Rollback:** a build without the profile never passes validation. Never
  unset the secret to ship without the camera; that is a reviewed PR that
  removes the hook, the entitlements split and the validator checks together.
  A shipped camera problem rolls forward with a higher version.

## GPUI release and the macOS + Linux switch (plan 262)

`.claude/skills/videorc-release/gpui.md` is how the GPUI app (plan 260) is built,
signed, notarised, published, switched on and rolled back. Read it in full
before any GPUI or switch step. The owner approved it on 7 December 2026 (Q210)
and answered plan 262's switch questions on 14 December 2026 (Q1 to Q8):

- **macOS:** the Electron bridge `0.39.0` ships first on Electron's feed, above
  the live GPUI feed (the B2 check in `release:upload:preflight:macos`). GPUI
  `0.39.1` on `updates/gpui/macos/` is the switch. Then
  `release:publish:gpui:macos` publishes the Mac download, its manifest and the
  changelog, and the web app setting serves the GPUI DMG. The signed betas since
  2026-12-08 count as the week on signed builds (Q3).
- **Linux:** the GPUI AppImage replaces the Electron one as the download
  (`release-linux-alpha.yml -f app=gpui`, an owner-waiver record, a create-only
  `release.json`, the web app setting), and
  `release:publish:gpui:linux-changelog` then publishes the entry that tells
  Electron AppImage users. The Electron `0.37.1-alpha.1` AppImage stays the
  previous version (Q5). Cloud on Linux is checked after the switch (Q7).
- **Windows:** the Electron Alpha stays the public Windows app (sections 3 and
  4, `docs/releases/windows-alpha-runbook.md`) until the owner switches. The
  first GPUI Windows Beta, `0.39.7-beta.1`, is being prepared on the GPUI
  Windows lane (`gpui.md`, "Windows (gaps B1)"). The Windows bridge build and
  `crossover-proof-windows` exist (#3178), but `WINDOWS_BRIDGE_FLOOR_VERSION` is
  unset, so no Windows bridge is released. The updater's way back is
  `docs/gpui/windows-updater.md` (#3179).
- **Rollback (Q4):** `VIDEORC_GPUI_UPDATE_FEED` off, so the web route itself
  answers `404`, plus the web app setting and manifest key back to Electron.
  Never delete feed objects.
- **Certificate (Q6):** renewed after the switch, before 2027-02-01; stop and
  raise it with the owner on 2027-01-15 if it is not done.

After the switch a coordinated release is the GPUI app on macOS, the GPUI
AppImage on Linux (both in `gpui.md`) and the Electron Windows Alpha, plus the
GPUI Windows Beta once the owner publishes one. Sections 1
and 2 then apply only to Electron Mac releases for installs held by an HTML
banner, and each is a bridge build (`gpui.md`, "Electron Mac releases after the
switch"). Agents build, sign, notarise and staple GPUI candidates; uploads, the
feed switch, web env changes, workflow changes, the version bumps, the Electron
bridge release and announcements stay the owner's. One standing exception: an
agent may dispatch the GPUI Windows candidate (`sign-windows-alpha.yml -f app=gpui`)
and approve the `windows-alpha-release` environment for that run, never
weakening its reviewer rule. Its feed upload and publish stay the owner's.

## Hard-won rules

- Use a bucket-less (host-only) endpoint for every origin, R2 account host or
  Neon `<branch-id>.storage.c-<N>.<region>.aws.neon.tech`. A bucket suffix
  causes doubled keys that upload successfully and then 404.
- Do not source process substitution under macOS Bash 3.2; write filtered env
  lines to a temporary file and source that file, or run the documented command
  under zsh.
- Follow every web redirect to the final storage response; a `302` alone is not
  proof. Verify the mirror route `/api/updates/mirror/` too: while a mirror is
  configured its final host differs from the primary's; with Neon as the single
  origin it serves the primary, never a 5xx.
- A forged TLS issuer on a storage host is a network block (Spain, matchday
  evenings), not an outage. Never bypass TLS; publish around it.
- Keep presigned updater redirects short-lived; never restore immutable caching.
- macOS updater order uses the numeric package version, not the Beta release ID.
- Windows updater order also uses the numeric package version; this is why every
  Alpha correction must bump it and return to `alpha.1`.
- Keep all macOS and Windows release, updater, pilot, and candidate prefixes
  isolated. A Windows action must never move a macOS pointer.
- Roll forward installed clients with a higher numeric version. Disable or
  restore web pointers for rollback; never overwrite immutable release bytes.
- Roll back the GPUI feed by turning `VIDEORC_GPUI_UPDATE_FEED` off (the route
  answers `404`), never by deleting `updates/gpui/` objects: storage would then
  answer through the presigned redirect (a `403`), which neither the apps nor the
  B2 check read as "feed off".
