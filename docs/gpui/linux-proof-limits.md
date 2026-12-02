# Linux proof limits: what ogre cannot prove (plan 260 D5)

Plan 260 proves the GPUI Linux port on one physical Linux machine: **ogre**
(review 2026-11-28, [plan 260](../../plans/260-gpui-rewrite.md) Phase 4;
owner decision: no second Linux box). This draft records the boundaries of
what ogre can prove so the Linux release notes state them plainly until each
area is proven elsewhere.

## What ogre does prove

ogre is a T2 MacBook Pro (`MacBookPro15,1`, Intel Core i7-8750H, 16 GB RAM)
running Omarchy 4.5.0 (Arch Linux family, rolling release) with Hyprland
0.56.2 and a private headless Sway lab (Wayland and X11/XWayland). On that
machine, Videorc proves:

- The GPUI app and backend running plan 257's smoke matrix on Hyprland and
  Sway (Wayland and X11 lab).
- Hardware H.264 encoding via VAAPI on `renderD128` (Intel UHD 630, `i915` /
  `iHD` driver 26.3.5, `libva` 2.24.0) and software fallback via `openh264`
  ([2026-11-23 acceptance record](../acceptance/2026-11-23-linux-l1.5-ogre.md)).
- Unsandboxed host execution of the AppImage, `.desktop` and icon
  registration, `videorc://` deep links, V4L2 camera capture, and host
  PipeWire/portal capture on Omarchy's rolling packages.

## What ogre cannot prove

| Area                                               | Why ogre cannot prove it                                                                                                                                                                                  | What stays unproven                                                                                                                                                                                                                                                                                   | Who or what can prove it later                                                                                                                                                                                                                                          |
| -------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **GNOME and KDE desktops**                         | ogre runs Hyprland and a headless Sway lab (both wlroots-based); it does not run Mutter or KWin.                                                                                                          | `xdg-desktop-portal-gnome` and `xdg-desktop-portal-kde` screen/window capture dialogs, `GlobalShortcuts` and `Inhibit` portals, Mutter/KWin window decorations and floating Preview stacking, fractional HiDPI scaling, and launcher/icon integration on GNOME 46+ and KDE Plasma 6.                  | Contributor physical Linux PCs running Ubuntu 24.04 LTS (GNOME 46+) and Fedora 41+ (KDE Plasma 6) against the [Linux physical acceptance checklist](../acceptance/linux-physical-acceptance-checklist.md).                                                              |
| **Intel and AMD GPU encoding (beyond ogre's GPU)** | ogre has only one usable hardware encoder, Intel UHD 630 (`i915`/`iHD`); its discrete AMD Radeon Pro 555X (`renderD129`, `amdgpu`) has been quarantined since a 2026-09-24 host hang and is never probed. | Newer Intel GPUs (Iris Xe, Arc, `xe` kernel driver), older Intel `i965`, unquarantined AMD `radeonsi` VAAPI probing and encoding stability, multi-GPU node selection without a pre-existing quarantine file, and NVIDIA GPUs (NVENC and proprietary Wayland surfaces).                                | Contributor physical Linux PCs with AMD (`radeonsi`), newer Intel (`iHD`/`xe`), and NVIDIA GPUs running `pnpm smoke:linux-encoder-acceptance` and `pnpm smoke:recording-matrix`. (GitHub Linux CI runners have no physical GPU and cover only probe/policy unit tests.) |
| **PipeWire versions**                              | ogre tracks Arch/Omarchy's rolling PipeWire, WirePlumber, and `pipewire-pulse` packages.                                                                                                                  | Older LTS and non-rolling PipeWire stacks (such as Ubuntu 24.04 LTS PipeWire 1.0.x, Debian 13, and Fedora releases): portal stream format negotiation, `libpipewire` ABI compatibility with the backend's `--wrap` shim, and long-session mic/audio timeline stability.                               | Multi-distro Linux CI container images (Ubuntu 24.04, Fedora, Debian) for `libpipewire` dynamic-link and PipeWire wrap ABI checks, plus contributor physical PCs on LTS/Fedora for real portal video and microphone runs.                                               |
| **Flatpak and Snap sandboxes**                     | ogre runs the unpacked binary and AppImage directly on the host with normal user filesystem and D-Bus access.                                                                                             | Confinement under bubblewrap (Flatpak) or AppArmor (Snap): portal-only file dialogs and recording/asset paths, restricted D-Bus and Secret Service access, `xdg-mime` / `videorc://` registration, `/dev/video*` camera permissions, `v4l2loopback` / `pkexec` boundaries, and sandboxed IPC sockets. | Dedicated Flatpak/Snap packaging and sandbox-smoke jobs in Linux CI images (startup, IPC, restricted filesystem/D-Bus boundaries), paired with contributor desktop runs for real portal, camera, and launcher checks.                                                   |
| **Distros other than ogre's**                      | ogre is a single rolling Arch-family installation (Omarchy 4.5.0); GitHub Actions Ubuntu 24.04 runners only compile and run headless tests with no desktop, GPU, camera, or portals.                      | Runtime compatibility on Ubuntu 24.04 LTS, Fedora 41+, Debian 13, and Linux Mint: system glibc and `libstdc++` versions, FUSE (`libfuse2`) AppImage mounting, Mesa/`libva` driver stacks, system font fallback, and distro-packaged desktop tools (`xdg-mime`, `update-desktop-database`).            | Multi-distro Linux CI container images (Ubuntu 24.04 LTS, Fedora 41+, Debian 13) for AppImage extraction/launch, shared-library resolution, and `desktop-file-validate` checks, plus contributor physical PCs for full desktop and media acceptance.                    |

## Use in the Linux release notes

Keep this list as the "Known proof limits" section of the Linux release
notes (see [linux-port-plan.md](../linux-port-plan.md) and
[plan 257](../../plans/257-linux-beta.md)) until a row is backed by kept
evidence from a contributor's physical Linux PC or a target-distro CI image.
When a row is proven, remove it from the release-notes limits and cite the
kept acceptance record or CI run in `docs/acceptance/`.
