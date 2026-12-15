#!/usr/bin/env python3
"""Decode the compressed blocks of written XISF units with decoders this crate does not use.

    python3 tools/independent-decode.py DIR

DIR holds `NNN.xisf` units beside `NNN.raw`, the bytes each unit's block holds before shuffling,
as the `#[ignore]`d test `local_validators::xisf_units_for_the_independent_decoders` of
`tests/conformance_write.rs` writes them. Each zlib subblock goes through Python's `zlib`
module, which is the system's zlib; each lz4 subblock through `LZ4_decompress_safe` of the
installed liblz4, loaded with `ctypes` (set LIBLZ4 to the library's path if `ctypes` does not
find it). A subblock whose two lengths are equal is stored uncompressed (XISF 1.0 §10.6.1) and
is copied. The block is then unshuffled from §10.6.3's prose and compared with the input.

This is maintainer-local evidence of § Independent validation in the write design. Neither
library is a dependency of the crate, and the source of neither is consulted: both are used
through their documented interfaces as black boxes. Exit status 0 when every unit decodes to
its input and each codec was decoded at least once, 1 otherwise.
"""

import ctypes
import ctypes.util
import os
import struct
import sys
import xml.etree.ElementTree as ET
import zlib

NS = "{http://www.pixinsight.com/xisf}"


def load_liblz4():
    path = os.environ.get("LIBLZ4") or ctypes.util.find_library("lz4")
    if not path:
        sys.exit("liblz4 not found: install it, or set LIBLZ4 to the library's path")
    lib = ctypes.CDLL(path)
    lib.LZ4_decompress_safe.argtypes = [
        ctypes.c_char_p,
        ctypes.c_char_p,
        ctypes.c_int,
        ctypes.c_int,
    ]
    lib.LZ4_decompress_safe.restype = ctypes.c_int
    lib.LZ4_versionString.restype = ctypes.c_char_p
    return lib


def lz4_decode(lib, data, size):
    out = ctypes.create_string_buffer(size)
    got = lib.LZ4_decompress_safe(data, out, len(data), size)
    if got != size:
        raise ValueError(f"liblz4 returned {got} for a subblock of {size} bytes")
    return out.raw


def unshuffle(data, item):
    """§10.6.3: the shuffled block holds the first byte of every whole item, then the second,
    and so on; bytes past the last whole item follow unaltered."""
    n = len(data) // item
    out = bytearray(data)
    for k in range(item):
        out[k : n * item : item] = data[k * n : (k + 1) * n]
    return bytes(out)


def header(unit):
    if unit[:8] != b"XISF0100":
        raise ValueError("not a monolithic XISF unit")
    (length,) = struct.unpack_from("<I", unit, 8)
    return ET.fromstring(unit[16 : 16 + length])


def decode(unit, element, lib, counts):
    """The block of `element`, decompressed and unshuffled."""
    location = element.get("location", "")
    if not location.startswith("attachment:"):
        raise ValueError(f"location {location!r}: only attachments are in the set")
    if element.get("byteOrder", "little") != "little":
        raise ValueError("a big-endian block is not in the set")
    _, position, size = location.split(":")
    stored = unit[int(position) : int(position) + int(size)]
    codec, total, *rest = element.get("compression").split(":")
    shuffled = codec.endswith("+sh")
    codec = codec.removesuffix("+sh")
    pairs = element.get("subblocks")
    if pairs:
        pieces = [tuple(int(x) for x in p.split(",")) for p in pairs.split(":")]
    else:
        pieces = [(len(stored), int(total))]
    out = bytearray()
    at = 0
    for c, u in pieces:
        piece = stored[at : at + c]
        at += c
        if c == u:
            out += piece
            counts["copied"] += 1
        elif codec == "zlib":
            out += zlib.decompress(piece)
            counts["zlib"] += 1
        elif codec == "lz4":
            out += lz4_decode(lib, piece, u)
            counts["lz4"] += 1
        else:
            raise ValueError(f"codec {codec!r} is not in the set")
    if at != len(stored) or len(out) != int(total):
        raise ValueError("the subblock sizes do not add up to the block")
    if shuffled:
        out = unshuffle(bytes(out), int(rest[0]))
    return bytes(out)


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__.strip().splitlines()[2].strip())
    directory = sys.argv[1]
    lib = load_liblz4()
    print(f"zlib {zlib.ZLIB_RUNTIME_VERSION}, liblz4 {lib.LZ4_versionString().decode()}")
    counts = {"zlib": 0, "lz4": 0, "copied": 0}
    units = failed = 0
    for name in sorted(os.listdir(directory)):
        if not name.endswith(".xisf"):
            continue
        path = os.path.join(directory, name)
        with open(path, "rb") as f:
            unit = f.read()
        with open(path.removesuffix(".xisf") + ".raw", "rb") as f:
            want = f.read()
        units += 1
        try:
            blocks = [e for e in header(unit).iter(NS + "Image") if e.get("compression")]
            if len(blocks) != 1:
                raise ValueError(f"{len(blocks)} compressed images, the set has one a unit")
            if decode(unit, blocks[0], lib, counts) != want:
                raise ValueError("the decoded block differs from the input")
        except Exception as e:  # every failure is reported against its unit, and counted
            print(f"FAILED {name}: {e}")
            failed += 1
    print(
        f"{units} units, {failed} failed; subblocks decoded: {counts['zlib']} by zlib, "
        f"{counts['lz4']} by liblz4, {counts['copied']} stored uncompressed and copied"
    )
    if units == 0 or failed or counts["zlib"] == 0 or counts["lz4"] == 0:
        sys.exit(1)


if __name__ == "__main__":
    main()
