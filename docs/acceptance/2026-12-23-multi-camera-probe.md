# Multi-camera probe (plan 279 M2a)

`pnpm probe:multi-camera` opens one to four cameras at once, each in its own
debug backend with its own data folder, and writes down each camera's first
frame, delivered rate, CPU and USB port.

## Fixture cameras, Warchief (Ryzen 9 9950X, Linux), 2026-12-23

Canvas 1920x1080 at 30 fps, 5 s per count, debug build, in the lab. The
machine was busy with other builds, so the CPU numbers are high rather than
low. A fixture camera draws its own picture and has no USB or MJPEG decode:
these numbers check the probe, they say nothing about real cameras.

| Cameras open | First frame (ms) | fps   | CPU per camera (% of one core) |
| ------------ | ---------------- | ----- | ------------------------------ |
| 1            | 59               | 29.93 | 3.0                            |
| 2            | 20 to 61         | 29.95 | 2.5 to 3.4                     |
| 3            | 22 to 95         | 29.97 | 4.8 to 5.2                     |
| 4            | 56 to 57         | 29.98 | 5.8 to 6.4                     |

## Still open

- Real cameras on any platform: they need the owner's go for the run
  (`VIDEORC_SMOKE_ALLOW_REAL_DEVICES=1`). Until then there is no measured
  MJPEG rate table for M4, no real CPU cost per camera, and no answer on four
  cameras at once or Desk View beside its phone's main camera on the Mac.
- Two real cameras on different ports of one controller, then on one hub: whether
  they share bandwidth decides how M4 groups its budgets.
- The USB speed on Windows: the probe names the port and leaves the speed empty.
  M4's own reader brings it.
- The fixture run on the Mac and on a Windows computer.
