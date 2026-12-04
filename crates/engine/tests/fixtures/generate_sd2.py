"""Generate a synthetic SD II PCM data fork and RFC 1740 AppleDouble companion.

The libsndfile writer produces the resource fork. The AppleDouble v2 directory
adds Finder information (entry 9) and the resource fork (entry 2). Libsndfile
also checks the finished pair against the original stereo samples.
"""

import ctypes as c
from ctypes.util import find_library
from pathlib import Path
import struct


class SoundInfo(c.Structure):
    _fields_ = [
        ("frames", c.c_int64), ("rate", c.c_int), ("channels", c.c_int),
        ("format", c.c_int), ("sections", c.c_int), ("seekable", c.c_int),
    ]


library = c.CDLL(find_library("sndfile"))
library.sf_open.argtypes = [c.c_char_p, c.c_int, c.POINTER(SoundInfo)]
library.sf_open.restype = c.c_void_p
library.sf_close.argtypes = [c.c_void_p]
library.sf_strerror.argtypes = [c.c_void_p]
library.sf_strerror.restype = c.c_char_p
for operation in (library.sf_readf_short, library.sf_writef_short):
    operation.argtypes = [c.c_void_p, c.POINTER(c.c_short), c.c_int64]
    operation.restype = c.c_int64

data = Path(__file__).with_name("synthetic-stereo.sd2")
sidecar = data.with_name(f"._{data.name}")
sidecar.unlink(missing_ok=True)
expected = (-8192, 8192, 0, -4096, 1234, -1234, 24576, -16384)
pcm = (c.c_short * len(expected))(*expected)
info = SoundInfo(0, 44100, 2, 0x160002, 0, 0)
file = library.sf_open(bytes(data), 0x20, c.byref(info))
assert file, library.sf_strerror(file)
assert library.sf_writef_short(file, pcm, 4) == 4
assert library.sf_close(file) == 0

raw = sidecar.read_bytes()
if raw[:4] != b"\x00\x05\x16\x07":
    header = struct.pack(">II16xHIIIIII", 0x51607, 0x20000, 2, 9, 50, 32, 2, 82, len(raw))
    sidecar.write_bytes(header + bytes(32) + raw)

info = SoundInfo()
file = library.sf_open(bytes(data), 0x10, c.byref(info))
assert file, library.sf_strerror(file)
assert (info.frames, info.rate, info.channels) == (4, 44100, 2)
assert library.sf_readf_short(file, pcm, 4) == 4
assert tuple(pcm) == expected
assert library.sf_close(file) == 0
