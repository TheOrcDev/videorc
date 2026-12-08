#!/usr/bin/env python3
"""A file dragged in from another desktop app, on the headless lab's X server.

Lab only: it refuses unless LAB_DIR is set, XDG_RUNTIME_DIR and SWAYSOCK lie
inside it, and DISPLAY is the lab's own Xwayland (":$LAB_X_NUM"). The pointer
is XTEST on that display, never a kernel input device.

    x11-drag.py png <path>                 writes a 1280x720 fixture PNG
    x11-drag.py source <file>              a GTK3 window ("Lab drag source")
                                           whose label drags <file> as
                                           text/uri-list (runs until killed)
    x11-drag.py drag <x1> <y1> <x2> <y2>   presses at (x1, y1), moves to
                                           (x2, y2) in steps, releases
"""
import ctypes
import os
import struct
import sys
import time
import zlib


def lab_problem():
    lab = os.environ.get("LAB_DIR", "")
    if not lab or not os.path.isabs(lab):
        return "LAB_DIR is not set: this is not the headless lab"
    real = lambda p: os.path.realpath(p)
    inside = lambda p: real(p) == real(lab) or real(p).startswith(real(lab) + os.sep)
    runtime = os.environ.get("XDG_RUNTIME_DIR", "")
    if not runtime or not inside(runtime):
        return f"XDG_RUNTIME_DIR ({runtime or 'unset'}) is not inside the lab ({lab})"
    sway = os.environ.get("SWAYSOCK", "")
    if not sway or not inside(sway):
        return f"SWAYSOCK ({sway or 'unset'}) is not inside the lab"
    x_num = os.environ.get("LAB_X_NUM", "")
    if not x_num or os.environ.get("DISPLAY") != f":{x_num}":
        return f"DISPLAY ({os.environ.get('DISPLAY', 'unset')}) is not the lab's Xwayland"
    return None


def write_png(path, width=1280, height=720):
    """A solid teal PNG (stdlib only)."""
    row = b"\x00" + bytes([0x1F, 0x8A, 0x8A]) * width
    raw = row * height

    def chunk(kind, data):
        body = kind + data
        return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body))

    png = (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(raw, 9))
        + chunk(b"IEND", b"")
    )
    with open(path, "wb") as out:
        out.write(png)


def source(path):
    os.environ["GDK_BACKEND"] = "x11"
    import gi

    gi.require_version("Gtk", "3.0")
    gi.require_version("Gdk", "3.0")
    from gi.repository import Gdk, GLib, Gtk

    uri = GLib.filename_to_uri(os.path.abspath(path), None)
    window = Gtk.Window(title="Lab drag source")
    window.set_default_size(320, 240)
    box = Gtk.EventBox()
    label = Gtk.Label(label=f"Drag {os.path.basename(path)}")
    box.add(label)
    window.add(box)
    box.drag_source_set(
        Gdk.ModifierType.BUTTON1_MASK,
        [Gtk.TargetEntry.new("text/uri-list", 0, 0)],
        Gdk.DragAction.COPY,
    )

    def data_get(_widget, _context, data, _info, _time):
        data.set_uris([uri])
        print("data asked for", flush=True)

    box.connect("drag-data-get", data_get)
    box.connect("drag-begin", lambda *_: print("drag-begin", flush=True))
    box.connect(
        "drag-failed", lambda _w, _c, result: print(f"drag-failed {result.value_nick}", flush=True)
    )
    box.connect("drag-end", lambda *_: print("drag-end", flush=True))
    window.connect("destroy", Gtk.main_quit)
    window.show_all()
    print("source ready", uri, flush=True)
    Gtk.main()


def drag(x1, y1, x2, y2, steps=30):
    x11 = ctypes.cdll.LoadLibrary("libX11.so.6")
    xtst = ctypes.cdll.LoadLibrary("libXtst.so.6")
    x11.XOpenDisplay.restype = ctypes.c_void_p
    x11.XOpenDisplay.argtypes = [ctypes.c_char_p]
    for name, args in (
        ("XFlush", [ctypes.c_void_p]),
        ("XSync", [ctypes.c_void_p, ctypes.c_int]),
        ("XCloseDisplay", [ctypes.c_void_p]),
    ):
        getattr(x11, name).argtypes = args
    xtst.XTestFakeMotionEvent.argtypes = [ctypes.c_void_p, ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_ulong]
    xtst.XTestFakeButtonEvent.argtypes = [ctypes.c_void_p, ctypes.c_uint, ctypes.c_int, ctypes.c_ulong]
    display = x11.XOpenDisplay(None)
    if not display:
        raise SystemExit("could not open the lab's display")

    def move(x, y, pause=0.02):
        xtst.XTestFakeMotionEvent(display, -1, int(x), int(y), 0)
        x11.XFlush(display)
        time.sleep(pause)

    # Xwayland can drop a client's first XTEST event: a throwaway move first.
    move(x1 - 5, y1 - 5, 0.2)
    move(x1, y1, 0.3)
    xtst.XTestFakeButtonEvent(display, 1, 1, 0)
    x11.XFlush(display)
    time.sleep(0.2)
    # A first few pixels to start the drag, then the way across.
    for step in range(1, 6):
        move(x1 + step * 3, y1 + step * 3, 0.03)
    for step in range(1, steps + 1):
        move(x1 + (x2 - x1) * step / steps, y1 + (y2 - y1) * step / steps)
    # Hover over the drop target, as a person does, then let go.
    for _ in range(10):
        move(x2, y2, 0.05)
    xtst.XTestFakeButtonEvent(display, 1, 0, 0)
    x11.XSync(display, 0)
    time.sleep(0.5)
    x11.XCloseDisplay(display)
    print("dropped", x1, y1, "->", x2, y2, flush=True)


def main():
    if len(sys.argv) < 2:
        raise SystemExit(__doc__)
    command = sys.argv[1]
    if command == "png":
        write_png(sys.argv[2])
        return
    problem = lab_problem()
    if problem:
        raise SystemExit(f"REFUSING: {problem}")
    if command == "source":
        source(sys.argv[2])
    elif command == "drag":
        drag(*(int(float(v)) for v in sys.argv[2:6]))
    else:
        raise SystemExit(__doc__)


if __name__ == "__main__":
    main()
