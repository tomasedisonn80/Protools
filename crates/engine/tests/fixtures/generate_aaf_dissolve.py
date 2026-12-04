"""Generate the original SoundCraft AAF test with a linear audio dissolve."""

from fractions import Fraction
from pathlib import Path
import struct
import sys
import tempfile
import wave

import aaf2
from aaf2.auid import AUID

OUTPUT = Path(__file__).with_name("synthetic-audio-dissolve.aaf")
DISSOLVE = AUID("0c3bea44-fc05-11d2-8a09-006008143e6f")
LEVEL = AUID("e4962320-2267-11d3-8a4c-0050040ef7d2")
LINEAR = AUID("5b6c85a4-0ede-11d3-80a9-006008143e6f")


def generate():
    with tempfile.TemporaryDirectory() as folder, aaf2.open(str(OUTPUT), "w") as aaf:
        clips = []
        for name, level, offset in [("Outgoing", 16384, 480), ("Incoming", 8192, 960)]:
            wav = Path(folder) / f"{name}.wav"
            with wave.open(str(wav), "wb") as media:
                media.setparams((1, 2, 48000, 12000, "NONE", "not compressed"))
                media.writeframes(struct.pack("<h", level) * 12000)
            master = aaf.create.MasterMob(name)
            aaf.content.mobs.append(master)
            source = master.import_audio_essence(str(wav))
            clips.append(master.create_source_clip(source.slot_id, start=offset, length=7200))

        definition = aaf.create.OperationDef(DISSOLVE, "OperationDef_MonoAudioDissolve", "Audio dissolve")
        definition.media_kind = "Sound"
        definition["NumberInputs"].value = 2
        definition["IsTimeWarp"].value = False
        aaf.dictionary.register_def(definition)
        aaf.dictionary.register_def(aaf.create.ParameterDef(LEVEL, "ParameterDef_Level", "Mix proportion", "Rational"))
        aaf.dictionary.register_def(aaf.create.InterpolationDef(LINEAR, "LinearInterp", "Linear mix between points"))

        group = aaf.create.OperationGroup(DISSOLVE, length=2400, media_kind="Sound")
        curve = aaf.create.VaryingValue(LEVEL, LINEAR)
        curve.add_keyframe(0, 0)
        curve.add_keyframe(1, 1)
        group.parameters.append(curve)
        transition = aaf.create.Transition(media_kind="Sound", length=2400)
        transition["CutPoint"].value = 1200
        transition["OperationGroup"].value = group

        composition = aaf.create.CompositionMob("Audio dissolve")
        aaf.content.mobs.append(composition)
        slot = composition.create_timeline_slot(48000)
        slot.name = "Edit"
        sequence = aaf.create.Sequence(media_kind="Sound")
        sequence.components.extend([aaf.create.Filler("Sound", length=600), clips[0], transition, clips[1]])
        sequence.length = 12600
        slot.segment = sequence


def verify():
    with aaf2.open(str(OUTPUT)) as aaf:
        [composition] = aaf.content.compositionmobs()
        [slot] = composition.slots
        gap, left, dissolve, right = slot.segment.components
        assert (slot.edit_rate, slot.segment.length, gap.length) == (48000, 12600, 600)
        assert (left.start, left.length, dissolve.length, right.start, right.length) == (480, 7200, 2400, 960, 7200)
        assert dissolve["CutPoint"].value == 1200
        assert dissolve["OperationGroup"].value.operation.auid == DISSOLVE
        [curve] = dissolve["OperationGroup"].value.parameters
        assert curve.interpolationdef.auid == LINEAR and curve.parameterdef.auid == LEVEL
        assert [(Fraction(point.time), Fraction(point.value)) for point in curve.pointlist] == [(0, 0), (1, 1)]
        print("pyaaf2 verified a 2400-frame linear dissolve starting at frame 5400, source in-points 480 and 960, and total timeline length 12600")


if __name__ == "__main__":
    if "--check" not in sys.argv:
        generate()
    verify()
