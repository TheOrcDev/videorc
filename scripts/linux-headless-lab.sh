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
#   VIDEORC_LAB_DISPLAY_WAIT_S  how long the lab's display may take (default 20)
# Sway, grim, swaymsg, dbus-run-session and bwrap must be installed (or in
# the prefix). Stops only the Sway it started.
#
# It fails closed: the command runs only once the lab's own Wayland and Sway
# sockets are up inside the lab's runtime dir, never on the host's display.
# DISPLAY is never passed in (no X fallback, not :0), and inside bubblewrap
# the host's X sockets (/tmp/.X11-unix) and its Wayland and Hyprland sockets
# are masked. `--guard` checks an environment the way the lab does just
# before the command runs (scripts/lib/linux-headless-lab.test.mjs).
set -euo pipefail

refuse() {
  echo "linux-headless-lab: refusing to run: $*" >&2
  exit 3
}

# The lab's own display, or a refusal: DISPLAY unset, the runtime dir and
# both sockets inside LAB_DIR. `--guard-exec` (inside bubblewrap) also
# refuses while any X socket is visible, then runs the command.
lab_guard() {
  [ -z "${DISPLAY:-}" ] || refuse "DISPLAY is set (${DISPLAY}); the lab never uses an X server"
  [ -n "${LAB_DIR:-}" ] || refuse "LAB_DIR is not set"
  case "${XDG_RUNTIME_DIR:-}" in
    "$LAB_DIR"/*) ;;
    *) refuse "XDG_RUNTIME_DIR (${XDG_RUNTIME_DIR:-unset}) is not inside the lab ($LAB_DIR)" ;;
  esac
  case "${WAYLAND_DISPLAY:-}" in
    "" | */*) refuse "WAYLAND_DISPLAY (${WAYLAND_DISPLAY:-unset}) is not a socket name in the lab's runtime dir" ;;
  esac
  [ -S "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY" ] || refuse "the lab's Wayland socket $XDG_RUNTIME_DIR/$WAYLAND_DISPLAY is not up"
  case "${SWAYSOCK:-}" in
    "$LAB_DIR"/*) ;;
    *) refuse "SWAYSOCK (${SWAYSOCK:-unset}) is not inside the lab" ;;
  esac
  [ -S "$SWAYSOCK" ] || refuse "the lab's Sway socket $SWAYSOCK is not up"
}

case "${1:-}" in
  --guard)
    lab_guard
    echo "linux-headless-lab: guard ok ($WAYLAND_DISPLAY in $XDG_RUNTIME_DIR)"
    exit 0
    ;;
  --guard-exec)
    shift
    lab_guard
    for socket in /tmp/.X11-unix/X*; do
      [ -e "$socket" ] && refuse "an X socket is visible ($socket)"
    done
    exec "$@"
    ;;
esac

if [ $# -eq 0 ]; then
  echo "usage: $0 <command...>" >&2
  exit 2
fi
if [ "$(uname -s)" != Linux ]; then
  echo "linux-headless-lab: Linux only" >&2
  exit 2
fi

LAB_SCRIPT="$(cd "$(dirname "$0")" && pwd)/$(basename "$0")"
HOST_RUNTIME="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}"
LAB_DIR="${VIDEORC_LAB_DIR:-$(mktemp -d "${TMPDIR:-/tmp}/videorc-headless-lab.XXXXXX")}"
LAB_DIR="$(mkdir -p "$LAB_DIR" && cd "$LAB_DIR" && pwd)"
RENDER_NODE="${VIDEORC_LAB_RENDER_NODE:-/dev/dri/renderD128}"
SIZE="${VIDEORC_LAB_SIZE:-1920x1600}"
WAIT_S="${VIDEORC_LAB_DISPLAY_WAIT_S:-20}"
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

export LAB_DIR LAB_SCRIPT HOST_RUNTIME RENDER_NODE WAIT_S
export XDG_RUNTIME_DIR="$LAB_DIR/runtime"
# Nothing of the desktop's session leaks in.
unset DISPLAY XAUTHORITY WAYLAND_DISPLAY SWAYSOCK HYPRLAND_INSTANCE_SIGNATURE DBUS_SESSION_BUS_ADDRESS

exec dbus-run-session -- bash -c '
  set -euo pipefail
  WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 sway -c "$LAB_DIR/sway.conf" >"$LAB_DIR/sway.log" 2>&1 &
  SWAY_PID=$!
  echo "$SWAY_PID" >"$LAB_DIR/sway.pid"
  trap "kill $SWAY_PID 2>/dev/null || true; wait $SWAY_PID 2>/dev/null || true" EXIT
  SWAYSOCK=""
  WL=""
  for _ in $(seq 1 $((WAIT_S * 4))); do
    SWAYSOCK=$(find "$XDG_RUNTIME_DIR" -maxdepth 1 -name "sway-ipc.*.$SWAY_PID.sock" -print -quit)
    WL=$(find "$XDG_RUNTIME_DIR" -maxdepth 1 -name "wayland-*" ! -name "*.lock" -print -quit)
    [ -S "$SWAYSOCK" ] && [ -S "$WL" ] && break
    sleep 0.25
  done
  [ -S "$SWAYSOCK" ] && [ -S "$WL" ] || {
    echo "linux-headless-lab: the lab display did not come up in ${WAIT_S}s (see $LAB_DIR/sway.log)" >&2
    exit 1
  }
  export SWAYSOCK WAYLAND_DISPLAY="$(basename "$WL")"
  export XDG_SESSION_TYPE=wayland XDG_CURRENT_DESKTOP=sway
  # The host session, masked inside the sandbox: its X sockets, its Wayland
  # sockets and Hyprland'"'"'s.
  masks=(--tmpfs /tmp/.X11-unix)
  for socket in "$HOST_RUNTIME"/wayland-*; do
    [ -e "$socket" ] && masks+=(--ro-bind /dev/null "$socket")
  done
  [ -d "$HOST_RUNTIME/hypr" ] && masks+=(--tmpfs "$HOST_RUNTIME/hypr")
  echo "[lab] $LAB_DIR WAYLAND_DISPLAY=$WAYLAND_DISPLAY sway pid $SWAY_PID"
  bwrap --bind / / --dev-bind /dev /dev --tmpfs /dev/input \
    --tmpfs /dev/dri --dev-bind "$RENDER_NODE" "$RENDER_NODE" "${masks[@]}" \
    --unsetenv DISPLAY --unsetenv XAUTHORITY -- \
    bash "$LAB_SCRIPT" --guard-exec "$@"
' linux-headless-lab "$@"
