"""Executable discovery and an explicit neutral two-CLI color check."""

import secrets
import shutil
import struct
import zlib

from .protocol import RuntimeBlocked, decode
from .runner import Runtime, binary


def probe(routes=None):
    if routes is None:
        return {k: bool(shutil.which(k)) for k in ("codex", "claude")}
    return {phase: bool(binary(routes.route(phase))) for phase in ("W", "R1")}


def _tiny_png(shade):
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    gray = isinstance(shade, int)
    n = 1 if gray else 64
    pixel = bytes([shade]) if gray else bytes(shade)
    header = struct.pack(">II5B", n, n, 8, 0 if gray else 2, 0, 0, 0)
    pixels = zlib.compress((b"\0" + pixel * n) * n)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", pixels) + chunk(b"IEND", b"")


def smoke(routes):
    runtime = Runtime(routes)
    colors = {"blue": (0, 0, 255), "yellow": (255, 255, 0), "green": (0, 255, 0), "red": (255, 0, 0)}
    images = tuple(_tiny_png(rgb) for rgb in colors.values())
    prompt = 'Name the four solid colors in image order. Return only JSON {"colors":["..."]} with one lowercase English word per image.'
    report = {}
    for phase in ("W", "R1"):
        try:
            res = runtime.run(phase, prompt, secrets.token_hex(32), timeout=120, images=images)
            report[phase] = decode(res.text) == {"colors": list(colors)}
        except RuntimeBlocked:
            report[phase] = False
    return report
