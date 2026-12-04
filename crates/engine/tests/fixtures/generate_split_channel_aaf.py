"""Generate the original SoundCraft linked split-channel fixture with pyaaf2 1.7.1 (MIT)."""

from pathlib import Path
from tempfile import TemporaryDirectory
import struct
import wave

import aaf2
from aaf2.auid import AUID


def media_file(folder, filename):
    path = Path(folder) / filename
    with wave.open(str(path), "wb") as media:
        media.setparams((1, 2, 48000, 0, "NONE", "not compressed"))
        media.writeframes(struct.pack("<1600h", *([0] * 1600)))
    return path


def linked_mob(document, folder, name):
    filename = name + ".wav"
    mob = document.create.SourceMob(name)
    document.content.mobs.append(mob)
    slot = mob.import_audio_essence(str(media_file(folder, filename)), offline=True)
    slot.origin = 0
    slot["PhysicalTrackNumber"].value = 1
    locator = document.create.NetworkLocator()
    locator["URLString"].value = filename
    mob.descriptor["Locator"].append(locator)
    return mob, slot.slot_id


if __name__ == "__main__":
    fixture = Path(__file__).with_name("synthetic-split-channel.aaf")
    with TemporaryDirectory() as folder, aaf2.open(str(fixture), "w") as document:
        left, left_slot = linked_mob(document, folder, "Synthetic left")
        right, right_slot = linked_mob(document, folder, "Synthetic right")
        # Fixture-local dictionary ID. The declared operation and its ordered inputs
        # identify the channel combination, rather than the names of the linked files.
        def_id = AUID("5ee9b89c-6ab9-4c7f-8034-ad9a9b7ef943")
        definition = document.create.OperationDef(def_id, "OperationDef_AudioChannelCombiner", "Combine linked mono channels")
        definition.media_kind = "sound"
        definition["NumberInputs"].value = 2
        definition["IsTimeWarp"].value = False
        document.dictionary.register_def(definition)

        scene = document.create.CompositionMob("Synthetic linked stereo")
        document.content.mobs.append(scene)
        slot = scene.create_sound_slot(48000)
        slot.name = "Stereo edit"
        slot.origin = 0
        gap = document.create.Filler("sound", length=125)
        combiner = document.create.OperationGroup(def_id, length=500, media_kind="sound")
        combiner.segments.append(left.create_source_clip(left_slot, start=317, length=500))
        combiner.segments.append(right.create_source_clip(right_slot, start=411, length=500))
        slot.segment.components.extend([gap, combiner])
        slot.segment.length = 625
