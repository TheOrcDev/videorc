#!/usr/bin/env bash
# The Linux sweeps' private session (plan 260, Linux switch step 2): a
# headless Sway on its own runtime dir and D-Bus session bus, with the
# command run inside bubblewrap so it sees no input device and no display
# card, only the GPU's render node. It never touches the desktop's own
# session, its displays (a panel can't wake), its keyboard or its input
# source.
#
#   scripts/linux-headless-lab.sh <command...>
#   scripts/linux-headless-lab.sh pnpm proof:linux-input -- --scenarios <file> --out <dir>
#
# Env:
#   VIDEORC_LAB_DIR          state dir (default: a new one under $TMPDIR)
#   VIDEORC_LAB_SIZE         output size (default 1920x1600, as the sweeps: the
#                            Studio's lower panels sit below 1080)
#   VIDEORC_LAB_RENDER_NODE  GPU render node (default /dev/dri/renderD128)
#   VIDEORC_LAB_SWAY_PREFIX  a sway unpacked outside the system (its usr/bin
#                            and usr/lib go first on PATH/LD_LIBRARY_PATH)
# Sway, grim, swaymsg, dbus-run-session and bwrap must be installed (or in
# the prefix). Stops only the Sway it started.
set -euo pipefail

if [ $# -eq 0 ]; then
  echo "usage: $0 <command...>" >&2
  exit 2
fi
if [ "$(uname -s)" != Linux ]; then
  echo "linux-headless-lab: Linux only" >&2
  exit 2
fi

LAB_DIR="${VIDEORC_LAB_DIR:-$(mktemp -d "${TMPDIR:-/tmp}/videorc-headless-lab.XXXXXX")}"
RENDER_NODE="${VIDEORC_LAB_RENDER_NODE:-/dev/dri/renderD128}"
SIZE="${VIDEORC_LAB_SIZE:-1920x1600}"
if [ -n "${VIDEORC_LAB_SWAY_PREFIX:-}" ]; then
  export PATH="$VIDEORC_LAB_SWAY_PREFIX/usr/bin:$PATH"
  export LD_LIBRARY_PATH="$VIDEORC_LAB_SWAY_PREFIX/usr/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
fi
for tool in sway swaymsg grim dbus-run-session bwrap; do
  command -v "$tool" >/dev/null || {
    echo "linux-headless-lab: $tool is not installed" >&2
    exit 2
  }
done
[ -e "$RENDER_NODE" ] || {
  echo "linux-headless-lab: no render node $RENDER_NODE" >&2
  exit 2
}

mkdir -p "$LAB_DIR/runtime"
chmod 700 "$LAB_DIR/runtime"
cat >"$LAB_DIR/sway.conf" <<CONF
output * mode ${SIZE}@60Hz scale 1
output * bg #18232d solid_color
seat * hide_cursor 1000
xwayland disable
default_border none
focus_follows_mouse no
CONF

export LAB_DIR RENDER_NODE
export XDG_RUNTIME_DIR="$LAB_DIR/runtime"
# Nothing of the desktop's session leaks in.
unset DISPLAY WAYLAND_DISPLAY SWAYSOCK HYPRLAND_INSTANCE_SIGNATURE DBUS_SESSION_BUS_ADDRESS

exec dbus-run-session -- bash -c '
  set -euo pipefail
  WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 sway -c "$LAB_DIR/sway.conf" >"$LAB_DIR/sway.log" 2>&1 &
  SWAY_PID=$!
  echo "$SWAY_PID" >"$LAB_DIR/sway.pid"
  trap "kill $SWAY_PID 2>/dev/null || true; wait $SWAY_PID 2>/dev/null || true" EXIT
  for _ in $(seq 1 80); do
    SWAYSOCK=$(find "$XDG_RUNTIME_DIR" -maxdepth 1 -name "sway-ipc.*.$SWAY_PID.sock" -print -quit)
    WL=$(find "$XDG_RUNTIME_DIR" -maxdepth 1 -name "wayland-*" ! -name "*.lock" -print -quit)
    [ -n "$SWAYSOCK" ] && [ -n "$WL" ] && break
    sleep 0.25
  done
  [ -S "${SWAYSOCK:-}" ] || { echo "linux-headless-lab: sway did not start (see $LAB_DIR/sway.log)" >&2; exit 1; }
  export SWAYSOCK WAYLAND_DISPLAY="$(basename "$WL")"
  export XDG_SESSION_TYPE=wayland XDG_CURRENT_DESKTOP=sway
  echo "[lab] $LAB_DIR WAYLAND_DISPLAY=$WAYLAND_DISPLAY sway pid $SWAY_PID"
  bwrap --bind / / --dev-bind /dev /dev --tmpfs /dev/input \
    --tmpfs /dev/dri --dev-bind "$RENDER_NODE" "$RENDER_NODE" -- "$@"
' linux-headless-lab "$@"
