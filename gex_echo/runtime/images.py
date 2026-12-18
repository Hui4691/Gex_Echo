"""Validate PNGs in order; never accept file paths, URLs or other media."""

import struct
import zlib

from .protocol import check, sha


def _png(blob):
    check(
        57 <= len(blob) <= 5 * 1024 * 1024 and blob.startswith(b"\x89PNG\r\n\x1a\n"), "BLOCKED_RUNTIME"
    )
    # Envelope/CRC checks, not a decoder. Provenance must be checked by the source adapter.
    pos, has_data = 8, False
    while pos + 12 <= len(blob):
        size, kind = struct.unpack_from(">I4s", blob, pos)
        end = pos + 8 + size
        check(
            end + 4 <= len(blob)
            and zlib.crc32(blob[pos + 4 : end]) == struct.unpack_from(">I", blob, end)[0],
            "BLOCKED_RUNTIME",
        )
        if pos == 8:
            check(kind == b"IHDR" and size == 13, "BLOCKED_RUNTIME")
            width, height = struct.unpack_from(">II", blob, pos + 8)
            check(0 < width <= 8000 and 0 < height <= 8000, "BLOCKED_RUNTIME")
        elif kind == b"IEND":
            check(size == 0 and end + 4 == len(blob) and has_data, "BLOCKED_RUNTIME")
            return
        elif kind == b"IDAT":
            has_data |= size > 0
        else:
            check(kind not in (b"IHDR", b"acTL"), "BLOCKED_RUNTIME")
        pos = end + 4
    check(False, "BLOCKED_RUNTIME")


def manifest(images, *, with_review=False):
    check(
        type(images) is tuple
        and len(images) <= (5 if with_review else 4)
        and all(type(item) is bytes for item in images)
        and sum(map(len, images)) <= 9 * 1024 * 1024,
        "BLOCKED_RUNTIME",
    )
    for blob in images:
        _png(blob)
    return [sha(blob) for blob in images]
