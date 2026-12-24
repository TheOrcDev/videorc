# Linux dev loop

How to develop and verify Videorc on a Linux box. First run on real hardware
2026-09-24 (ogre: T2 MacBook Pro, Omarchy 4.0.4, Hyprland/Wayland, Intel UHD
630 plus Radeon Pro 555X).

Linux is a public Alpha on its way to Beta (`linux-port-plan.md`, plan 257).
L1 through L6 packaging exist and have shipped as owner-waived Alpha
releases. A private Linux Alpha candidate can be stored from protected
`main`; nothing in this document is public release authorization, which stays
with the release owner and the release skill.

## One-time setup

Prerequisites: Node 24.x (mise or nvm both work; `.node-version` names the
version CI uses), `rustup` (it installs the Rust version `rust-toolchain.toml`
names), git, and a distribution with PipeWire and `xdg-desktop-portal` plus its
compositor backend (`xdg-desktop-portal-hyprland`, `-gnome`, or `-kde`) running in the user
session. Corepack installs the repository's pinned pnpm 11.

```bash
corepack enable
corepack install
pnpm install
pnpm ffmpeg:fetch:linux   # trimmed LGPL FFmpeg source build -> vendor/ffmpeg/linux-x64
```

Building trimmed Linux FFmpeg needs `gcc`, `g++`, `make`, `pkg-config`,
`libva-dev`, `libdrm-dev`, `libpulse-dev`, `meson`, and `ninja-build` (`nasm`
is used when installed, or built from the pinned source tarball in
`vendor/ffmpeg/trimmed-pin.json`). The script verifies every tarball SHA-256,
reuses the staged bundle when the recipe SHA-256 matches, executes the binary,
and fails closed unless the build is LGPL-only with VAAPI, OpenH264, `dav1d`,
and every allowlisted component and zero unbundled `DT_NEEDED` libraries. Dev
mode wires the vendored `ffmpeg`/`ffprobe` in automatically
(`resolvePackagedFfmpegBinDir` in `apps/desktop/src/main/index.ts`).

### Device access

Camera and render nodes are group-owned. The user must be in both groups, then
log out and back in:

```bash
sudo usermod -aG video,render "$USER"
```

If a camera still refuses to open before the next login, a temporary ACL is
the fallback (it does not survive a device re-plug; group membership is the
real fix):

```bash
sudo setfacl -m "u:$USER:rw" /dev/video0
```

### Camera modes and hotplug (plan 257 S2)

The camera asks for one of its own V4L2 modes (read once per device with
`VIDIOC_ENUM_FMT`/`ENUM_FRAMESIZES`/`ENUM_FRAMEINTERVALS`): the most picture
that fits the canvas at the session rate, MJPEG above 720p and raw
(NV12, then YUYV) at or below. Frames are piped at that native size and
the compositor scales them. Health → Preview shows the mode as
**Camera format** (`1280 × 720 NV12 · 30 fps`). `v4l2-ctl --list-formats-ext
-d /dev/video0` (package `v4l-utils`) lists the same modes.

Cameras appear and disappear in the picker on their own: the backend
watches `/dev` and `/dev/v4l/by-id` with inotify. To check it with a USB
webcam (the probe asks you to unplug and replug it):

```bash
VIDEORC_DEV_BACKEND_PROFILE=release VIDEORC_HOTPLUG_CAMERA_NAME="<part of its name>" \
  pnpm probe:linux-camera-hotplug
```

Without a spare webcam, `VIDEORC_HOTPLUG_UVC_INTERFACE=<usb interface>`
(from `ls /sys/bus/usb/drivers/uvcvideo/`) unbinds and rebinds a built-in
camera with `sudo -n` instead.

Check that the portal and PipeWire are live before expecting any capture
path to work later:

```bash
systemctl --user status pipewire xdg-desktop-portal
```

## Safe GPU environment

On a multi-GPU host, pin VAAPI to one render node before the first launch.
Whichever node you pin is the only one the app probes; every other node is
listed in diagnostics as `skipped`. On ogre the Intel node is safe and the
AMD node hangs the whole host on VAAPI encode. Since plan 257 S5 ogre's
quarantine names the AMD GPU by driver, so `auto` with nothing set probes
only Intel whichever number each GPU boots with (that is how L1.5 was
accepted on 2026-11-23); pin anyway on a new multi-GPU box until the app has
seen it once:

The numbering is not stable: on ogre `renderD128` has been the Intel node on
some boots and the AMD node on others (2026-10-20), and following a
hard-coded `renderD128` hung the AMD card. Check the drivers on every boot
and pin the node by its driver, never by its number:

```bash
for d in /sys/class/drm/renderD*; do echo "$d $(readlink "$d/device/driver")"; done
intel=$(for d in /sys/class/drm/renderD*; do
  [ "$(basename "$(readlink "$d/device/driver")")" = i915 ] && echo "/dev/dri/$(basename "$d")"
done)
if [ -n "$intel" ]; then
  export LIBVA_DRIVER_NAME=iHD
  export LIBVA_DRIVERS_PATH=/usr/lib/dri
  export LIBVA_DEVICE=$intel
  export VIDEORC_LINUX_VAAPI_DEVICE=$intel
else
  # A blank pin means "probe every unquarantined node": never export one.
  echo "no i915 render node: do not pin, use openh264" >&2
  export VIDEORC_LINUX_H264_ENCODER=openh264
fi
# Only while diagnosing the bridge: the software encoder only.
# export VIDEORC_LINUX_H264_ENCODER=openh264
```

`VIDEORC_LINUX_H264_ENCODER=auto|vaapi|openh264` picks the encoder; `auto` is
the default. The loop above prints the driver behind each node (i915, xe,
amdgpu, …).

The backend remembers a probe that never returned. Before it probes a node it
writes `linux-vaapi/probe-in-progress.json` under the app data directory; if
that file is still there at the next start, the node moves to
`linux-vaapi/quarantined.json` and is never probed again unless
`VIDEORC_LINUX_VAAPI_DEVICE` names it explicitly. A probe that is still
running after 20 s is quarantined on the spot (its FFmpeg is killed, the
entry carries `timedOutAfterSecs`) and nothing else is probed until the
next start. After a host hang, plant the quarantine entry by hand before the
next launch rather than letting the app discover it a second time.

Entries name the GPU, not the node number: a node matches an entry by PCI
address (`device`), else by `driver`, else by node name, so a boot that swaps
the numbers still keeps the hung GPU out. Plant `node`, `driver` and `device`
read from the same node, found by its driver (never by a remembered number).
This prints one entry per amdgpu node; put the entries in a JSON array in
`quarantined.json`. Keep every field: a list that does not parse reads as
empty.

```bash
now=$(date +%s)
for d in /sys/class/drm/renderD*; do
  [ "$(basename "$(readlink "$d/device/driver")")" = amdgpu ] || continue
  printf '{"node": "%s", "driver": "amdgpu", "device": "%s", "ffmpegPath": "planted by hand", "probeStartedAtUnixSecs": %s, "quarantinedAtUnixSecs": %s}\n' \
    "$(basename "$d")" "$(basename "$(readlink "$d/device")")" "$now" "$now"
done
```

Smoke profiles are isolated, but they also read the machine's list in
`~/.videorc/linux-vaapi/quarantined.json` (never writing it), so an unpinned
smoke on ogre still skips the AMD GPU.

`cargo test -p videorc-backend` never probes a render node and never touches
the real quarantine (#1027): without `VIDEORC_DATABASE_PATH` the tests use a
throwaway quarantine directory, and the encoder resolver answers with the
OpenH264 fallback unless `VIDEORC_LINUX_VAAPI_DEVICE` names the one node a
test may probe.

## Run the app

```bash
cargo build -p videorc-backend   # after every pull, before any smoke
pnpm dev   # electron-vite + cargo run of the backend (first run compiles Rust)
```

`pnpm dev` runs `cargo run --quiet`, which prints nothing while the debug
backend recompiles (5-7 min on ogre), so an in-app smoke launched on a stale
build used to time out at 90 s with misleading "GPU process launch failed"
noise from the SIGTERMed Electron. The smoke launcher now runs
`cargo build -p videorc-backend` itself before starting the launch clock
(bounded by `VIDEORC_SMOKE_PREBUILD_TIMEOUT_MS`, default 20 min; opt out
with `VIDEORC_SMOKE_SKIP_PREBUILD=1`) and prints `[smoke:prebuild] …`
lines; a timeout says "Backend still compiling" instead of GPU noise.

Make sure `WAYLAND_DISPLAY`, `DISPLAY`, and `DBUS_SESSION_BUS_ADDRESS` are set
when launching from a service or over SSH: `systemctl --user
show-environment` prints the session's values.

### Where things are

- App data (owned-process ledger, `linux-vaapi/` probe files, settings):
  `$XDG_CONFIG_HOME/Videorc` (Electron's `appData` on Linux, usually
  `~/.config/Videorc`), or `VIDEORC_APP_DATA_DIR` when set.
- Backend and Electron logs: the terminal that runs `pnpm dev`. The ogre
  launcher (`~/.local/bin/videorc-dev`) tees them to
  `$XDG_RUNTIME_DIR/videorc-dev/pnpm-dev.log`.
- Recordings: the Library folder the app reports in Settings.

### One dev instance at a time

A running dev app and any smoke that launches the app share the global
owned-process ledger, so the second launch reaps the first backend. Stop the
dev app before running `pnpm smoke:backend-single-instance` or any
`smoke:*` command, or isolate the smoke with `VIDEORC_APP_DATA_DIR` and
`VIDEORC_USER_DATA_DIR` pointing at scratch directories.

## Release backend for pacing evidence

`pnpm dev` runs a DEBUG backend, and its pacing numbers (encoder bridge
input fps, CPU RGB→YUV conversion, repeated frames) are not evidence of the
shipped binary. Set `VIDEORC_DEV_BACKEND_PROFILE=release` to make `pnpm dev`
(and every smoke that launches it, including the launcher's prebuild) run
`cargo run --release` from `target/release`. Use it for any OpenH264 pacing
claim (Plan 0005); keep the debug default for everything else.

## Portal screen capture (L4)

Screen and window capture on Linux go through `org.freedesktop.portal.ScreenCast`
and PipeWire (Plan 0006). The device list carries exactly two entries,
`screen:portal:monitor` and `window:portal:window`; the compositor's own
picker chooses the real source on the first start, and the backend keeps the
portal restore token beside the database (`linux-portal/restore-tokens.json`)
so later starts are silent. A refused token drops back to the picker once.
The named states reach the renderer as the usual `preview.screen.status`:
`starting` while the picker is up, `live` (message names the portal and
PipeWire), `permission-needed` when the picker was cancelled,
`source-missing` when the compositor revoked the share or no portal backend
is reachable, with the fix named in the message.

```bash
pnpm smoke:linux-portal-capture   # first run: click Share in the picker
VIDEORC_PORTAL_EXPECT=any pnpm smoke:linux-portal-capture   # unattended: a truthful refusal passes
```

Frames are memcpy'd BGRA into the shared screen frame store; DMA-BUF import
is a follow-up. Hyprland needs `xdg-desktop-portal-hyprland`; GNOME and KDE
use their own portal backends.

## Preview (L5)

Linux has no native preview surface by design. The Preview window shows the
Electron proof surface (`electron-proof-surface` / `electron-browser-window`,
the same uncompressed latest-wins BMP presenter Windows ships as its
fallback), fed by the CPU compositor and the portal screen store. Status,
supervisor and health copy say "Linux CPU preview" and never claim
`native-surface` or a CAMetalLayer. Gate:

```bash
pnpm probe:preview-lifecycle:linux   # VIDEORC_EXPECT_LINUX_PROOF=1, asserts proof surface live, polling on, no native claim
```

Phase D (portal pixels on the proof surface): after a granted
`screen:portal:monitor` stream, apply ScreenOnly and confirm the Electron
BMP window is no longer synthetic.

```bash
pnpm smoke:portal-preview-proof   # first run: click Share in the picker
VIDEORC_PORTAL_EXPECT=any pnpm smoke:portal-preview-proof   # unattended: a truthful refusal passes
```

Success looks like `compositorState=live`, `sourcePixelsPresent=true`, and
`surfaceSource` of `screen` (never `synthetic`). Portal IDs stay non-native
(`isNative*` false); the proof path must remain `electron-proof-surface`.
Do not enable AMD VAAPI / renderD129 for this smoke.

## Packaged run (L6 / Plan 0008)

`pnpm package:desktop:linux` builds an unsigned x64 AppImage after `package:backend`, `ffmpeg:fetch:linux`, and `scripts/preflight-linux-package.mjs`. Ubuntu 24.04 remains the named packaging box; ogre can produce the artifact for smoke. Dispatch `release-linux-alpha.yml` from protected `main` to store a private candidate; the owner then publishes it as an owner-waived Alpha (see `docs/releases/release-runbook.md`). There is no promote workflow and no updater feed yet: Linux gets a changelog notice, not a self-update. Send the Linux Discord announcement once the release is public (`pnpm release:notify:discord <releaseId> --dry-run` first; never print `VIDEORC_DISCORD_RELEASE_WEBHOOK`).

## Verify gates that work on Linux

Cheap, no Electron (run these first):

```bash
pnpm typecheck
pnpm test:scripts
pnpm --filter @videorc/desktop test
cargo test -p videorc-backend
cargo clippy -p videorc-backend -- -D warnings
```

In-app encoder bridge, one backend at a time, without the acceptance host
gate. This is the first thing to run on a new box, software encoder first:

```bash
VIDEORC_LINUX_H264_ENCODER=openh264 \
VIDEORC_MATRIX_ONLY=1080p30 \
VIDEORC_MATRIX_PRINT_BRIDGE_DIAGNOSTICS=1 \
VIDEORC_SMOKE_FFMPEG_PATH=$PWD/vendor/ffmpeg/linux-x64/bin/ffmpeg \
node scripts/smoke-recording-matrix-app.mjs
```

Repeat with `VIDEORC_LINUX_H264_ENCODER=vaapi` and the device pin from above.
The printed bridge diagnostics carry the selected backend, the render node
list with drivers and probe states, and the FFmpeg stderr tail. A "Broken
pipe" on the raw video writer is the stop ladder killing FFmpeg after the
output progress timeout; the verdict is the stderr line before it.

Named-box L1.5 acceptance (both backends, writes
`linux-encoder-acceptance.json` next to the recordings):

```bash
VIDEORC_LINUX_TESTER_NAME="<person>" \
VIDEORC_LINUX_TESTER_MACHINE="<specific box>" \
VIDEORC_LINUX_PHYSICAL_HARDWARE=1 \
pnpm smoke:linux-encoder-acceptance
```

Any named physical Linux x64 box qualifies. The evidence records the
distribution, kernel, render nodes with their drivers, and the VAAPI pin.
Virtual machines and CI runners still do not count.

Microphone continuity and clean Stop (plan 257 S1). One launch, N takes of
a real session (microphone + camera + portal screen by default) with a
continuous tone playing into the microphone; every whole second of each file
must carry the tone, the analyzer must pass, and Stop must end FFmpeg with
no TERM/KILL. `--load-cpus 8` runs eight owned busy loops for the whole run
(`stress-ng --cpu 8` without stress-ng). On ogre the tone goes into the lab
sink `videorc_lab_speech` and is recorded through `videorc_lab_mic`:

```bash
VIDEORC_DEV_BACKEND_PROFILE=release \
VIDEORC_SMOKE_FFMPEG_PATH=$PWD/vendor/ffmpeg/linux-x64/bin/ffmpeg \
VIDEORC_SMOKE_OUTPUT_DIR=$HOME/linux-beta/s1/quiet \
pnpm smoke:linux-mic-continuity -- --takes 10 --recording-ms 60000
```

Reuse the output directory between runs: the portal restore token lives in
its profile. A static scene repeats frames by design, so freeze and repeat
findings are advisory there; timing claims need a quiet box (load under 2).

## Videorc Camera (plan 214 D: spike P0c and the F4 acceptance)

Videorc Camera on Linux is a v4l2loopback device the app writes YUYV
1920×1080 at 30 fps into. It is hidden in every build until this spike
passes on a named box (`PROVEN` in
`crates/videorc-backend/src/virtual_camera_linux.rs`); a tester flips it to
`true` locally for the run and reports.

1. Install the module (DKMS builds it for the running kernel; the app's
   Output page shows this same line for the detected distribution):

   ```bash
   sudo apt install v4l2loopback-dkms      # Ubuntu, Debian, Pop!_OS, Mint
   sudo dnf install v4l2loopback           # Fedora (RPM Fusion free)
   sudo pacman -S v4l2loopback-dkms        # Arch, Omarchy (ogre), Manjaro
   ```

2. Load it with Videorc's parameters (the app's Load module button runs
   exactly this through `pkexec`; `exclusive_caps=1` keeps the device out
   of Chrome's list until a writer holds it, `card_label` is how the app
   finds the device in `/sys/class/video4linux/*/name`):

   ```bash
   sudo modprobe v4l2loopback exclusive_caps=1 card_label="Videorc Camera" video_nr=42
   cat /sys/class/video4linux/video42/name   # Videorc Camera
   ```

   **Secure Boot:** a DKMS module is unsigned, so a box with Secure Boot on
   refuses it: modprobe says `Key was rejected by service` or
   `Required key not available`. Either enroll a Machine Owner Key and sign
   the module (`mokutil`, the distribution's DKMS signing hook), or turn
   Secure Boot off in firmware. Record which the box needed. If the
   baseline box cannot load it at all, that is the plan's STOP condition:
   Linux ships guidance only.

3. P0c, the spike: a scratch writer outside the tree (or the app with
   `PROVEN` flipped and the switch on) sets YUYV 1920×1080 on
   `/dev/video42` and writes a pattern at 30 fps. Read it back for 10 s:

   ```bash
   ffmpeg -f v4l2 -framerate 30 -video_size 1920x1080 -i /dev/video42 -t 10 -f null - 2>&1 | tail -3
   ```

   Pass: `fps=30` (±1) in FFmpeg's progress line, no "Device or resource
   busy", and `v4l2-ctl --list-devices` (package `v4l-utils`) names the
   device `Videorc Camera`. Then Chrome Meet (chrome://settings/content/camera
   or a meet.google.com preview) and Zoom list "Videorc Camera" and show
   the picture.

4. The app (P0c with the app, and F4): with `PROVEN = true`, build the
   backend and launch the dev app. Output → Camera for other apps shows
   `ready`; turn Videorc Camera on. Check, in this order: the FFmpeg read
   above gets 30 fps for 10 s; Chrome lists the camera only while the
   switch is on (off closes the device, and `exclusive_caps` hides it);
   Record → Stop during the read keeps the camera at 30 fps; Hide screen
   shows the frost in Meet within a second. Then
   `pnpm smoke:virtual-camera` (plan 214 F1) once it lands.

5. The states, by eye: with the module uninstalled the page shows the
   distribution's install command as one copyable line (with an unknown
   distribution, the page's own "with your package manager" line) and
   "Load module"; installed but not loaded, the same line and the button
   (one polkit prompt; cancelling says so); a load Secure Boot refuses, a
   failed status with the Machine Owner Key words that stays until the
   module is loaded or removed; loaded by another app under its own label
   (OBS's `card_label="OBS Virtual Camera"`), a failed status with the
   unload and reload lines; loaded, `ready` within a second without a
   relaunch. The backend re-probes every second until the device exists
   and every ten seconds after; `sudo modprobe -r v4l2loopback` while on
   must turn the status to unavailable with the lost device named, and a
   reload must bring it back on its own.

Report: the distribution and kernel, Secure Boot state and what it
needed, the FFmpeg fps line, which apps listed the camera, and the
`framePipeline` counters (`virtualCameraPushed`, `virtualCameraRepeated`,
`virtualCameraConvertMsMax`: the convert must stay under 4 ms p95 on the
box). Never bundle, build or sign the module into the app.

## Never do this

- Never run an encode probe, by hand or through the app, against a node the
  app has quarantined or that a previous run has shown to hang.
- Never run encode probes in parallel. One FFmpeg encode at a time on a box
  whose GPU behaviour is not yet known.
- Never run FFmpeg VAAPI by hand against a render node without the same
  device pin the app uses. A manual probe on the wrong node hung ogre for
  the whole session and forced an unclean reboot (2026-09-24).
- Do not treat a passing 128x72 probe as proof that a 1080p session works.
  The app probes with the session's real encode arguments for that reason.

## Colour tags on a recorded artifact

The matrix and the L1.5 acceptance require BT.709 video-range tags in the
H.264 stream itself. Check an artifact with:

```bash
ffprobe -v error -select_streams v:0 \
  -show_entries stream=color_space,color_primaries,color_transfer,color_range \
  -of default=nw=1 <file>
```

All four must read `bt709` / `bt709` / `bt709` / `tv`. Both Linux arms
stamp the raw frames with `setparams` before encoding AND rewrite the SPS
afterwards (`h264_metadata` bitstream filter): libopenh264 writes no VUI on
its own (Plan 053), and `h264_vaapi` on the bundled FFmpeg builds the VUI
from the frame properties and drops the context colour options for
primaries/transfer (ogre, Plan 0002). The VAAPI probe runs the same
stamped filter chain.

## The VAAPI probe command

Every VAAPI probe logs its exact FFmpeg command line at `info`
("VAAPI probe on renderD128 (standard profile): …"); the recording matrix
smoke forwards those lines to its own log unconditionally, and with
`VIDEORC_MATRIX_PRINT_BRIDGE_DIAGNOSTICS=1` its printed diagnostics line
carries `linuxVaapiArgProfile`, `linuxRenderNodes` and any named fallback
reason. The backend tries the
standard argument set (VBR, no B-frames) first and, only if the same node
rejects it, a compat set (constant bitrate, no B-frames) as defence in depth.
Both sets pin the level in `h264_vaapi`'s own spelling (`-level 4`, not
`-level 4.0`).

Neither set may use B-frames. `h264_vaapi` defaults to `bf=2`, and that
reorder delay deadlocks FFmpeg's `-shortest` sync queue whenever audio
arrives after the first video frames. In the app that is every session,
because bridge audio waits for the video epoch. On ogre `renderD128`
(2026-09-27) video stalled at about frame 4 until Stop and the audio FIFO
backed up. When no packet got out before the stall, the session failed the
8s "positive output media progress" gate. A standalone FIFO replay with
audio 300ms late reproduced it. `-bf 0` and libopenh264 ran clean.

Finding from the ogre bisect (Plan 0001, 2026-09-24): Intel iHD's
"Failed to end picture encode issue: 24" was the `-level 4.0` spelling.
`h264_vaapi`'s `-level` is an integer option whose named constants are
`4`, `4.1`, `4.2`, `5`, … so `4.0` parses as `level_idc = 4`, an illegal
level the driver rejects at end-of-picture. Rate control and B-frames were
never the cause. Expect `linuxVaapiArgProfile: "standard"` in the bridge
diagnostics on a healthy node; a `compat` selection now means a real driver
rejection worth a bisect: copy the logged standard command and remove one
item at a time (`-rc_mode VBR` → `CBR`, drop
`-flags +global_header`, drop `-force_key_frames`, 1080p → 720p) and record
the first passing set and every failing stderr in the test report.

`pnpm smoke:backend-single-instance` asserts the "after reaping … :<pid>"
log line; run it with no other dev instance sharing the app-data directory.
