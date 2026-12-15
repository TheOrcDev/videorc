#!/usr/bin/env python3
"""A virtual pointer for the lab's headless Sway (plan 263 R6).

The lab's Sway runs with no input devices, so its seat has no pointer
capability and `swaymsg seat - cursor press button1` reaches no client. This
creates one `zwlr_virtual_pointer_v1` device on the seat and keeps it until
stdin closes or the process is stopped; the clicks themselves are still the
ones `swaymsg seat - cursor ...` sends. Plain Wayland wire protocol over the
socket, no bindings needed.

    wayland-virtual-pointer.py   # prints `ready` once the device exists
"""

import os
import signal
import socket
import struct
import sys

DISPLAY_ID = 1
REGISTRY_ID = 2


def pad(data: bytes) -> bytes:
    return data + b"\0" * ((4 - len(data) % 4) % 4)


def string(value: str) -> bytes:
    raw = value.encode() + b"\0"
    return struct.pack("<I", len(raw)) + pad(raw)


def message(object_id: int, opcode: int, args: bytes = b"") -> bytes:
    return struct.pack("<II", object_id, ((8 + len(args)) << 16) | opcode) + args


class Wire:
    def __init__(self) -> None:
        runtime = os.environ["XDG_RUNTIME_DIR"]
        name = os.environ.get("WAYLAND_DISPLAY", "wayland-0")
        path = name if name.startswith("/") else os.path.join(runtime, name)
        self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.sock.connect(path)
        self.buffer = b""
        self.next_id = 3

    def new_id(self) -> int:
        value = self.next_id
        self.next_id += 1
        return value

    def send(self, data: bytes) -> None:
        self.sock.sendall(data)

    def events(self):
        while True:
            while len(self.buffer) >= 8:
                object_id, word = struct.unpack_from("<II", self.buffer)
                size = word >> 16
                if len(self.buffer) < size:
                    break
                body = self.buffer[8:size]
                self.buffer = self.buffer[size:]
                yield object_id, word & 0xFFFF, body
            chunk = self.sock.recv(65536)
            if not chunk:
                raise ConnectionError("the compositor closed the connection")
            self.buffer += chunk

    def roundtrip(self, on_event) -> None:
        callback = self.new_id()
        self.send(message(DISPLAY_ID, 0, struct.pack("<I", callback)))  # wl_display.sync
        for object_id, opcode, body in self.events():
            if object_id == callback and opcode == 0:
                return
            if object_id == DISPLAY_ID and opcode == 0:  # wl_display.error
                code = struct.unpack_from("<II", body)
                raise RuntimeError(f"wayland error {code}")
            on_event(object_id, opcode, body)


def main() -> int:
    wire = Wire()
    wire.send(message(DISPLAY_ID, 1, struct.pack("<I", REGISTRY_ID)))  # get_registry
    globals_ = {}

    def on_event(object_id: int, opcode: int, body: bytes) -> None:
        if object_id == REGISTRY_ID and opcode == 0:  # wl_registry.global
            name, length = struct.unpack_from("<II", body)
            interface = body[8 : 8 + length - 1].decode()
            offset = 8 + len(pad(body[8 : 8 + length]))
            (version,) = struct.unpack_from("<I", body, offset)
            globals_[interface] = (name, version)

    wire.roundtrip(on_event)
    manager_global = globals_.get("zwlr_virtual_pointer_manager_v1")
    if manager_global is None:
        print("no zwlr_virtual_pointer_manager_v1 on this compositor", file=sys.stderr)
        return 1
    manager = wire.new_id()
    name, version = manager_global
    bind = struct.pack("<I", name) + string("zwlr_virtual_pointer_manager_v1")
    bind += struct.pack("<II", min(version, 1), manager)
    wire.send(message(REGISTRY_ID, 0, bind))
    pointer = wire.new_id()
    # create_virtual_pointer(seat: null, id)
    wire.send(message(manager, 0, struct.pack("<II", 0, pointer)))
    wire.roundtrip(lambda *_: None)
    print("ready", flush=True)

    signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
    try:
        sys.stdin.read()
    finally:
        wire.send(message(pointer, 8))  # destroy
    return 0


if __name__ == "__main__":
    sys.exit(main())
