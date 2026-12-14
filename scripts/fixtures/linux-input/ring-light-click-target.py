#!/usr/bin/env python3
"""Ring light click target (plan 263 R6), for scripts/smoke-ring-light-linux.mjs.

A plain GTK 4 window, full screen where a window manager allows it (else
the size it is given, at the origin), that writes every button press to a
log as `press <button> <x> <y>` in window coordinates. The smoke puts it
under the ring light and clicks through the band and the middle.

    ring-light-click-target.py <log> <width> <height>

Prints `ready` once the window is mapped. Runs on Wayland and on X11
(GTK picks the backend from the environment).
"""

import sys

import gi

gi.require_version("Gtk", "4.0")
from gi.repository import Gtk  # noqa: E402

TITLE = "ring-light-click-target"
APP_ID = "dev.videorc.RingLightClickTarget"


def main() -> int:
    if len(sys.argv) != 4:
        print(__doc__, file=sys.stderr)
        return 2
    log_path = sys.argv[1]
    width, height = int(sys.argv[2]), int(sys.argv[3])

    def log(line: str) -> None:
        with open(log_path, "a", encoding="utf-8") as handle:
            handle.write(line + "\n")

    def activate(app: Gtk.Application) -> None:
        window = Gtk.ApplicationWindow(application=app, title=TITLE)
        window.set_default_size(width, height)
        window.set_decorated(False)
        area = Gtk.DrawingArea()
        area.set_hexpand(True)
        area.set_vexpand(True)
        window.set_child(area)

        click = Gtk.GestureClick()
        click.set_button(0)

        def pressed(gesture: Gtk.GestureClick, _count: int, x: float, y: float) -> None:
            log(f"press {gesture.get_current_button()} {x:.0f} {y:.0f}")

        click.connect("pressed", pressed)
        area.add_controller(click)

        def mapped(_widget: Gtk.Widget) -> None:
            print("ready", flush=True)

        window.connect("map", mapped)
        window.fullscreen()
        window.present()

    app = Gtk.Application(application_id=APP_ID)
    app.connect("activate", activate)
    return app.run([sys.argv[0]])


if __name__ == "__main__":
    sys.exit(main())
