#!/usr/bin/env python3
"""The test window of the Linux Hide screen check (plan 210 D8).

One full-screen window. Its top left part (JUDGED_REGION in
scripts/lib/hide-screen-linux-gates.mjs) is Fixture Alpha's picture, as
scripts/fixtures/fixture-window.swift draws it: red, a darker letter, a
counter, a white block that goes one place further with every redraw, and the
content clock, which is the time the picture was drawn. The rest stays plain
for the camera. Keep the fractions in step with CONTENT_CLOCK and REDRAW_BLOCK
in scripts/lib/smart-scenes-gate.mjs.

stdout: `ready pid=<pid> bounds=<w>x<h>` once it is on the screen, then
`shown seq=<n> drawn_ms=<epoch ms> place=<0..11> at_ms=<epoch ms>` for every picture the
desktop says it has put on the screen: when it was drawn and when it was seen.
A desktop that does not say it gets no line, and then nothing is proven by it.

`--print-cells <epoch ms>` prints the clock's 17 cells and ends (for the tests;
it needs no desktop).
"""
import argparse
import os
import sys
import time

REGION = 0.66
CLOCK_X0, CLOCK_X1, CLOCK_Y0, CLOCK_Y1 = 0.45, 0.97, 0.03, 0.10
DATA_BITS = 14
STEP_MS = 8
REDRAW_PLACES = 12


def clock_cells(epoch_ms):
    """Guards 1 and 0, the data bits, parity: contentClockCells in Swift."""
    value = (epoch_ms // STEP_MS) & ((1 << DATA_BITS) - 1)
    bits = [(value >> bit) & 1 == 1 for bit in range(DATA_BITS - 1, -1, -1)]
    return [True, False, *bits, sum(bits) % 2 == 1]


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--print-cells", type=int)
    parser.add_argument("--fps", type=int, default=30)
    args = parser.parse_args()
    if args.print_cells is not None:
        print("".join("1" if on else "0" for on in clock_cells(args.print_cells)))
        return 0

    import gi

    gi.require_version("Gtk", "4.0")
    from gi.repository import GLib, Gtk

    app = Gtk.Application(application_id="dev.theorcdev.videorc.HideScreenFixture")
    state = {"frame": 0, "ready": False}
    waiting = []

    def draw(_area, cr, full_w, full_h):
        cr.set_source_rgb(0.816, 0.125, 0.122)
        cr.paint()
        w, h = full_w * REGION, full_h * REGION
        cr.select_font_face("DejaVu Sans", 0, 1)
        cr.set_source_rgba(0, 0, 0, 0.22)
        cr.set_font_size(h * 0.55)
        box = cr.text_extents("A")
        cr.move_to(w / 2 - box.width / 2 - box.x_bearing, h / 2 - box.height / 2 - box.y_bearing)
        cr.show_text("A")
        cr.set_source_rgba(1, 1, 1, 0.9)
        cr.set_font_size(28)
        cr.move_to(16, 56)
        cr.show_text(f"{state['frame']:08d}")
        # The sweeping block: 12 places over the left 40 % of the picture.
        place = (state["frame"] % REDRAW_PLACES) / REDRAW_PLACES
        cr.set_source_rgba(1, 1, 1, 0.95)
        cr.rectangle(place * (w * 0.4 - w * 0.06), h * 0.92, w * 0.06, h * 0.08)
        cr.fill()
        # Last, so the time is as late as it can be.
        drawn_ms = int(time.time() * 1000)
        cells = clock_cells(drawn_ms)
        clock = _area.get_frame_clock()
        waiting.append((clock.get_frame_counter(), drawn_ms, state["frame"]))
        cell = w * (CLOCK_X1 - CLOCK_X0) / len(cells)
        for index, on in enumerate(cells):
            level = 1 if on else 0
            cr.set_source_rgb(level, level, level)
            cr.rectangle(w * CLOCK_X0 + index * cell, h * CLOCK_Y0, cell, h * (CLOCK_Y1 - CLOCK_Y0))
            cr.fill()
        state["frame"] += 1
        if not state["ready"] and state["frame"] > 5:
            state["ready"] = True
            print(f"ready pid={os.getpid()} bounds={full_w}x{full_h}", flush=True)

    def activate(running):
        window = Gtk.ApplicationWindow(application=running, title="Videorc Fixture Alpha")
        window.set_decorated(False)
        area = Gtk.DrawingArea()
        area.set_draw_func(draw)
        window.set_child(area)
        window.fullscreen()
        window.present()

        def tick():
            report()
            area.queue_draw()
            return True

        def report():
            clock = area.get_frame_clock()
            while waiting:
                counter, drawn_ms, seq = waiting[0]
                timings = clock.get_timings(counter)
                if timings is not None and not timings.get_complete():
                    return
                waiting.pop(0)
                # Monotonic microseconds; 0 when the desktop did not say.
                seen = timings.get_presentation_time() if timings is not None else 0
                if seen:
                    at_ms = time.time() * 1000 - (GLib.get_monotonic_time() - seen) / 1000
                    place = seq % REDRAW_PLACES
                    print(f"shown seq={seq} drawn_ms={drawn_ms} place={place} at_ms={at_ms:.1f}", flush=True)

        GLib.timeout_add(max(1, round(1000 / args.fps)), tick)

    app.connect("activate", activate)
    return app.run([])


if __name__ == "__main__":
    sys.exit(main())
