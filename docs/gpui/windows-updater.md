# The GPUI app's Windows updater and its way back

Plan 260 WC-4.3, gap B7. How the GPUI app updates itself on Windows, what
happens when an update cannot finish, and how to prove both on a disposable
Windows 11 machine.

## What happens at the quit

1. The app downloads `Videorc-<version>-win-x64.exe` from the feed into
   `updater\download\videorc-update-installer.exe`, checks its size and
   SHA-512 against `latest.yml`, then its Authenticode signature (publisher
   compiled in from `VIDEORC_WINDOWS_PUBLISHER_NAME`) and its
   `ProductVersion` (`crates/videorc-updater/src/windows_install.rs`). A
   refused file is deleted at once.
2. At the quit, once the backend confirmed its stop, the app re-checks the
   locked file and starts it detached with `/S /UPDATED` (plus `/LAUNCH` for
   Restart & install). The decision is `quit_install` in the same file.
3. The installer (`scripts/lib/gpui-windows-bundle.mjs`) never writes over
   the installed version:
   - **Stage.** It writes the new files and the uninstaller into
     `$INSTDIR\.videorc-update\new\`. A write that fails (a full disk) aborts
     with the installed version untouched (exit 3).
   - **Swap.** For each top-level item (`Videorc.exe`, `videorc-backend.exe`,
     `videorc-mcp.exe`, `videorc_wer_helper.dll`, `resources`,
     `Uninstall Videorc.exe`, in that order) it renames the installed one into
     `previous\`, makes the mark `placing\<item>`, and renames the new one
     into place. After the last item it makes the mark `swapped`. Renames
     inside one folder need no free space and no write access to the parent
     folder.
   - **Way back.** If a step fails (a file held open by another program),
     every item goes back where it was (exit 4): each marked item standing in
     the folder is the new one (also one only the new version has, such as a
     new `videorc-mcp.exe`) and goes into `discard\`, and each item in
     `previous\` comes back. The installed version runs, and with Restart &
     install it opens again. If putting an item back fails too, the work
     folder stays (exit 5) and the next run of the installer finishes the
     restore before anything else.
   - **Leftovers.** With the `swapped` mark down, nothing in the work folder
     ever goes back: the next run only deletes it, `previous\` first and the
     mark last, so old files that could not be deleted (an old
     `Videorc.exe`, part of `resources\` held open) never read as a swap that
     was cut off. Until they can be deleted, later updates exit 3 and the
     installed version stays.
   - **Power cut mid-swap.** The installer cannot finish or undo a swap while
     the machine is off: a power cut in the middle can leave the folder with
     no `Videorc.exe` (between its two renames) or with a mix of old and new
     items, and Videorc may not start. Running the installer again (the
     downloaded one, or any later one) fixes it: it puts the old version back
     from `previous\` and then installs. The swap order keeps `Videorc.exe` or
     the uninstaller in the folder at every step, so setup still accepts it.
   - Only after the swap: Electron's leftovers are deleted, shortcuts and the
     `videorc://` scheme are written, and Settings > Apps' `DisplayVersion`
     changes.

### What the app says

The installer runs after the app quit, so the app never sees its exit code. An
update (`/UPDATED`) that ends with 3, 4 or 5 writes `UpdateFailureCode` and
`UpdateFailureVersion` under `HKCU\Software\dc132180-0846-56c7-9bcd-5739e177950a`
before it opens the kept version again. The next launch of the installed app
reads both, removes them, and puts one entry behind the bell: what happened,
what to do, and **Try again** (Restart & install when the update is downloaded,
else a check, with Settings, About open). An update that installs removes both
values. Exit 2 (a refused folder, another setup running) leaves nothing.

The new version's installer writes the values and the old version reads them, so
the first update that can say this is the one after the version that ships it.

Why stage-and-swap, not a backup that is copied back: a backup copy needs
the space of a whole second install and a copy back can fail for the same
reason the first copy did. Renaming moves nothing on disk, and the installed
files are never opened for writing, so the failure that stops an update is
the one that leaves the old version whole.

The cost: while it runs, an update needs free space for a second copy of
the app on the install's drive (the staged `new\` folder). Without it the
staging write fails, the installer exits 3 and the installed version stays.

## Tests

- `scripts/lib/gpui-windows-update-swap.test.mjs` runs the installer's own
  swap functions, read out of the generated NSIS script, against a model
  install folder, from a full install, installs with fewer items and an
  Electron folder: N to N+1, staging failing, each rename and each mark
  failing in turn, each item held open, a failed restore finished by the
  next run, the process cut off after every change (and the next run cut off
  in turn), and the leftovers of a finished swap left alone. With a makensis
  (`VIDEORC_MAKENSIS=<path>`, and `NSISDIR` for the Linux build) it also
  compiles the script with warnings as errors.
- `scripts/lib/gpui-windows-bundle.test.mjs` pins the Install section's
  order (stage, check, swap, then cleanup and registry).
- `crates/videorc-updater/src/windows_install.rs` tests download, admit and
  quit end to end short of the spawn: a signed N+1 launches with
  `/S /UPDATED`, an unsigned, wrong-publisher or untrusted N+1 is refused and
  deleted, a changed installer is never run, and nothing installs over a
  backend that did not stop.

## The smoke: `pnpm smoke:gpui-updater:windows`

`scripts/smoke-gpui-updater-windows.mjs` installs N into a folder of its own,
serves N+1 from a feed on 127.0.0.1 and lets the app's own quit run the
installer: unsigned N+1 refused, wrong-publisher N+1 refused, a file of N
held open (N kept and still runs), then N+1 installed, then the installed
N+1 seeing no update. It needs a build with debug assertions on (only those
honour `VIDEORC_UPDATE_FEED_URL` and `VIDEORC_UPDATE_LOCAL_PUBLISHER_NAME`)
and refuses any other: such a build is a console-subsystem `Videorc.exe`,
checked before building and again on the installed copy before the first app
run, so no run can read the real feed. It needs only Node's own modules (no
`pnpm install` on the machine).

It trusts two self-signed code-signing certificates machine-wide and writes
the per-user Videorc registry keys, so it runs only on a disposable machine:
it refuses without `--disposable-machine`, unelevated, or with a Videorc
already installed. It removes the certificates and uninstalls its copy at the
end. `--dry-run` prints the plan anywhere.

### On the Warchief Win11 VM

1. **Debug build.** A `gpui-windows.yml` run uploads
   `gpui-windows-debug-build-<run>-<attempt>` (kept one day): the debug
   `Videorc.exe`, `videorc-backend.exe`, `videorc-mcp.exe`, their shader
   sources (`gpui-debug-shaders/`) and `vendor/ffmpeg/windows-x64/`.
   `gh run download <run> -n gpui-windows-debug-build-<run>-1 -D ~/b7/debug`.
2. **Build N and N+1 on Linux** (from a checkout of the branch). The smoke
   stages the debug binaries with the packager's own copy list
   (`pnpm package:gpui:windows` refuses a debug build: its `Videorc.exe` is a
   console-subsystem binary), sets `version.txt` to 9.0.0 and 9.0.1, and runs
   makensis:

   ```sh
   NSISDIR=~/.cache/w199-nsis node scripts/smoke-gpui-updater-windows.mjs --build-only \
     --binaries ~/b7/debug/target/debug --ffmpeg ~/b7/debug/vendor/ffmpeg/windows-x64 \
     --makensis ~/.cache/w199-nsis/linux/makensis --out ~/b7/smoke
   ```

   This leaves `~/b7/smoke/unsigned/Videorc-9.0.0-win-x64.exe` and
   `Videorc-9.0.1-win-x64.exe`.

3. **Copy to the VM** (from `clean-base`, started per `~/windows-vm/README.md`):
   the two installers to `C:\b7\unsigned\`, `git archive HEAD scripts package.json`
   unpacked to `C:\b7\repo\`, `~/b7/debug/target/debug/gpui-debug-shaders\`
   and `Videorc.exe` to `C:\b7\shaders\`, and a Node 24 zip unpacked to
   `C:\b7\node\`.
4. **Put the shader sources back** (the debug app opens them at the build
   runner's path):
   `C:\b7\node\node.exe C:\b7\repo\scripts\gpui-windows-debug-shaders.mjs restore --binary C:\b7\shaders\Videorc.exe --from C:\b7\shaders\gpui-debug-shaders`
5. **Run it in the console session** (an SSH session has no desktop for the
   app's window), elevated:

   ```bat
   schtasks /create /tn VideorcUpdaterSmoke /sc once /st 23:59 /it /rl highest /f /tr "conhost.exe --headless cmd /c C:\b7\node\node.exe C:\b7\repo\scripts\smoke-gpui-updater-windows.mjs --disposable-machine --installers C:\b7\unsigned --out C:\b7\out > C:\b7\run.log 2>&1"
   schtasks /run /tn VideorcUpdaterSmoke
   ```

   Read `C:\b7\run.log` and `C:\b7\out\report.json` over SSH. Each scenario
   prints `PASS` or `FAIL (...)`; the last line is `PASS: <out>` or
   `FAIL (n): <out>`. A run takes about 12 minutes (five app runs of up to
   `--quit-after` seconds, 120 by default, and two short ones).

6. Shut the VM down and revert it to `clean-base`.

### Not covered yet

- Two builds signed by the real publisher (the owner's signing workflow) and
  installed over each other on a physical PC: WC-4.3's own acceptance row.
- Restart & install (`/LAUNCH`) reopening the kept version after a failed
  swap: it needs a click in the app; the installer's macro is pinned by
  `gpui-windows-bundle.test.mjs`.
- The bell entry of a kept version ("What the app says" above) in a signed
  build: it needs an update that fails on a real install, from a version that
  already reads what the installer left.
