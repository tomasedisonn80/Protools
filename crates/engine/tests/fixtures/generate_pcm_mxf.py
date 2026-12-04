"""Generate original, synthetic PCM audio in an independent FFmpeg OP-Atom MXF file."""

from pathlib import Path
import struct
import subprocess

samples = [0] * 5760
samples[0] = -8192
samples[317] = 24576
path = Path(__file__).with_name("synthetic-mono-pcm.mxf")
args = ["ffmpeg", "-v", "error", "-y", "-f", "s16le", "-ar", "48000", "-ac", "1", "-i", "pipe:0"]
args += ["-c:a", "pcm_s24le", "-timecode", "01:00:00:00", "-f", "mxf_opatom", str(path)]
subprocess.run(args, input=struct.pack("<5760h", *samples), check=True)
