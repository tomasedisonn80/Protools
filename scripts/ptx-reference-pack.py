#!/usr/bin/env python3
"""Create an original DX-201 reference-open witness using the desktop project's engine CLI."""

import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import wave
import zipfile


RATE = 48_000
TRACKS = (
    ("Signal A", 240, 16_800, 1_200, 7_200, -6, -25),
    ("Signal B", 480, 11_040, 2_400, 24_000, -9, 25),
)


def make_wave(path, frequency, frames):
    with wave.open(str(path), "wb") as audio:
        audio.setparams((1, 2, RATE, 0, "NONE", "not compressed"))
        audio.writeframes(b"".join(struct.pack("<h", round(8192 * math.sin(2 * math.pi * frequency * i / RATE))) for i in range(frames)))


def need(condition, reason):
    if not condition:
        raise RuntimeError(reason)


def inspect(kit, ptx, originals):
    command = [sys.executable, kit / "tools/ptx_decode.py", ptx]
    native = json.loads(subprocess.check_output(command), parse_constant=lambda _: None)
    need(native["format"]["sample_rate"] == RATE, "Unexpected sample rate in native PTX")
    need([track["name"] for track in native["tracks"]] == [track[0] for track in TRACKS], "Unexpected PTX track list")
    regions = {region["name"]: region for region in native["regions"]}
    strips = {strip["track"]: strip for strip in native["strips"]}
    expected = []
    for i, (name, frequency, frames, offset, start, gain, pan) in enumerate(TRACKS):
        placed, = native["audio_placements"][name]
        region = regions[placed["clip_name"]]
        length = frames - offset
        need((placed["samples"], region["start"], region["length"]) == (start, offset, length), f"Unexpected PTX clip geometry for {name}")
        strip = strips[i]
        need(strip["volume_db"] == gain and strip["pan"][0][1] == pan, f"Unexpected PTX mixer settings for {name}")
        source = ptx.parent / "Audio Files" / f"{name}.wav"
        data = source.read_bytes()
        need(data == originals[name], f"PTX linked WAV differs from the generated source for {name}")
        expected.append({
            "track": name, "clip": placed["clip_name"], "source": f"Audio Files/{source.name}",
            "source_sha256": hashlib.sha256(data).hexdigest(), "frequency_hz": frequency,
            "source_offset_samples": offset, "timeline_start_samples": start,
            "clip_length_samples": length, "fader_db": gain, "pan_percent": pan,
        })
    return expected


def make_pack(args):
    output = args.output.absolute()
    need(not output.exists(), f"Archive already exists: {output}")
    with tempfile.TemporaryDirectory(prefix="dex-ptx-reference-") as directory:
        root = Path(directory)
        lines = []

        def add(command, **params):
            lines.append(f"{command} {json.dumps(params)}")

        add("session.new", name="DX-201 Reference", sample_rate=RATE, bit_depth=16)
        originals = {}
        for name, frequency, frames, offset, start, gain, pan in TRACKS:
            path = root / f"{name}.wav"
            make_wave(path, frequency, frames)
            originals[name] = path.read_bytes()
            add("file.import_audio", path=str(path), preserve_native=True, at=start, source_offset=offset)
            add("mix.volume", tracks=[name], db=gain)
            add("mix.pan", tracks=[name], pan=pan / 100)
        ptx = root / "Exported" / "DX-201 Reference.ptx"
        add("file.export_ptx", path=str(ptx))
        commands = root / "author.scscript"
        commands.write_text("\n".join(lines) + "\n", encoding="utf-8")
        env = dict(os.environ, SOUNDCRAFT_PTX_CONVERTER=str(args.converter))
        subprocess.run([args.cli, "script", commands], env=env, check=True)
        expected = inspect(args.kit, ptx, originals)
        evidence = {
            "workflow": "DX-201", "branch": "Codex-Dex", "build_revision": args.revision,
            "session": ptx.name, "sample_rate_hz": RATE, "ptx_sha256": hashlib.sha256(ptx.read_bytes()).hexdigest(),
            "tracks": expected, "linux_data_and_linked_media": "passed", "pro_tools_reference_open": "not run",
        }
        notes = [
            "DX-201 · Codex-Dex PTX reference open", "",
            "Extract the whole archive and keep Audio Files beside DX-201 Reference.ptx.",
            "Open the PTX in an authorized Pro Tools installation. Do not import it as AAF or create a new session.",
            "Confirm that both mono tracks and editable clips appear and that no linked audio is missing.",
            "With the main counter set to Samples, compare the clip starts and lengths against the values below.",
            "Play both regions and verify they are audible. Check the fader and pan settings in the mixer.",
            "Report the Pro Tools version, whether it opened, and any deviations or relink prompts.", "",
        ]
        for entry in expected:
            notes.append(f"{entry['track']}: {entry['timeline_start_samples']:,} start, {entry['clip_length_samples']:,} samples long, "
                         f"{entry['fader_db']} dB, pan {entry['pan_percent']:+}%, {entry['frequency_hz']} Hz.")
        notes += ["", "All audio was synthesized for this fixture. Linux inspection passed. Pro Tools has not opened this export yet."]
        prefix = "Codex-Dex-PTX-Reference/"
        staged_archive = root / "reference.zip"
        with zipfile.ZipFile(staged_archive, "w", compression=zipfile.ZIP_DEFLATED) as archive:
            archive.write(ptx, prefix + ptx.name)
            for entry in expected:
                archive.write(ptx.parent / entry["source"], prefix + entry["source"])
            archive.writestr(prefix + "OPEN-IN-PRO-TOOLS.txt", "\n".join(notes) + "\n")
            archive.writestr(prefix + "expected.json", json.dumps(evidence, indent=2) + "\n")
        with zipfile.ZipFile(staged_archive) as archive:
            need(archive.testzip() is None, "Archive integrity check failed")
            extracted = root / "relocated"
            archive.extractall(extracted)  # The entries above all have fixed, relative names.
        need(inspect(args.kit, extracted / prefix / ptx.name, originals) == expected, "Relocated PTX failed inspection")
        with output.open("xb") as stream:
            stream.write(staged_archive.read_bytes())
    print(output)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", type=lambda file: Path(file).resolve(), required=True, help="built Codex-Dex soundcraft-cli executable")
    parser.add_argument("--converter", type=lambda file: Path(file).resolve(), required=True, help="pinned ptxconv executable")
    parser.add_argument("--kit", type=lambda file: Path(file).resolve(), required=True, help="pinned ptx-session-kit checkout with Python inspector")
    parser.add_argument("--revision", required=True, help="Codex-Dex commit used to build the CLI")
    parser.add_argument("output", type=Path, help="new output ZIP file")
    make_pack(parser.parse_args())
