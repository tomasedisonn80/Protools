"""Generate the original SoundCraft AAF effect-media fixture with pyaaf2 1.7.1."""

from pathlib import Path
import struct
import sys
import tempfile
import wave

import aaf2
from aaf2.auid import AUID


DESTINATION = Path(__file__).with_name("synthetic-effect-media.aaf")
MEDIA = [("Dry voice", 317, 12288), ("Processed voice", 501, -24576)]
LENGTH = 96
START = 125


def generate():
    with tempfile.TemporaryDirectory() as directory, aaf2.open(str(DESTINATION), "w") as aaf:
        clips = []
        for name, offset, value in MEDIA:
            audio = Path(directory) / f"{name}.wav"
            samples = [0] * 1024
            samples[offset:offset + LENGTH] = [value] * LENGTH
            with wave.open(str(audio), "wb") as output:
                output.setparams((1, 2, 48000, len(samples), "NONE", "not compressed"))
                output.writeframes(struct.pack("<1024h", *samples))
            mob = aaf.create.MasterMob(name)
            aaf.content.mobs.append(mob)
            slot = mob.import_audio_essence(str(audio))
            clips.append(mob.create_source_clip(slot.slot_id, start=offset, length=LENGTH))

        effect_id = AUID("e2cd411b-ecac-403c-b854-0b4b7fd312e2")
        definition = aaf.create.OperationDef(effect_id, "OriginalFixtureEffect", "Test operation with a separate render")
        definition.media_kind = "sound"
        definition["NumberInputs"].value = 1
        definition["IsTimeWarp"].value = False
        aaf.dictionary.register_def(definition)
        group = aaf.create.OperationGroup(effect_id, length=LENGTH, media_kind="sound")
        group.segments.append(clips[0])
        group["Rendering"].value = clips[1]
        composition = aaf.create.CompositionMob("Effect media choices")
        aaf.content.mobs.append(composition)
        slot = composition.create_sound_slot(48000)
        slot.name = "Voice edit"
        slot.segment.components.extend([aaf.create.Filler("sound", length=START), group])
        slot.segment.length = START + LENGTH


def verify():
    with aaf2.open(str(DESTINATION)) as aaf:
        [composition] = aaf.content.compositionmobs()
        [slot] = composition.slots
        gap, operation = slot.segment.components
        assert (int(slot.edit_rate), gap.length, operation.length) == (48000, START, LENGTH)
        [original] = operation.segments
        rendered = operation["Rendering"].value
        for clip, (name, offset, value) in zip([original, rendered], MEDIA):
            assert (clip.mob.name, clip.start, clip.length) == (name, offset, LENGTH)
            source = clip.mob.slot_at(clip.slot_id).segment.mob
            essence = next(item for item in aaf.content.essencedata if item.mob_id == source.mob_id)
            pcm = struct.unpack("<1024h", essence.open("r").read())
            assert pcm[offset:offset + LENGTH] == (value,) * LENGTH
            assert pcm[offset - 1] == pcm[offset + LENGTH] == 0
            print(f"{name}: {LENGTH} samples at source offset {offset}, timeline {START}, PCM16 value {value}")


if __name__ == "__main__":
    if "--check" not in sys.argv:
        generate()
    verify()
