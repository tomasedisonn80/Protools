"""Generate the original SoundCraft linear AAF track-automation fixture."""

from fractions import Fraction
from pathlib import Path
import struct
import sys
import tempfile
import wave

import aaf2
from aaf2.auid import AUID


OUTPUT = Path(__file__).with_name("synthetic-track-volume.aaf")
MONO_GAIN = AUID("9d2ea894-0968-11d3-8a38-0050040ef7d2")
AMPLITUDE = AUID("e4962321-2267-11d3-8a4c-0050040ef7d2")
LINEAR = AUID("5b6c85a4-0ede-11d3-80a9-006008143e6f")
POINTS = [(Fraction(0), Fraction(1, 4)), (Fraction(1), Fraction(1))]
CLIP_START = 1200
SOURCE_IN = 480
CLIP_LENGTH = 24000


def generate():
    with tempfile.TemporaryDirectory() as folder:
        audio = Path(folder) / "Steady reference.wav"
        with wave.open(str(audio), "wb") as media:
            media.setparams((1, 2, 48000, CLIP_LENGTH + SOURCE_IN, "NONE", "not compressed"))
            media.writeframes(struct.pack(f"<{CLIP_LENGTH + SOURCE_IN}h", *([16384] * (CLIP_LENGTH + SOURCE_IN))))
        with aaf2.open(str(OUTPUT), "w") as aaf:
            master = aaf.create.MasterMob("Steady reference")
            aaf.content.mobs.append(master)
            source = master.import_audio_essence(str(audio))
            definition = aaf.create.OperationDef(MONO_GAIN, "OperationDef_MonoAudioGain", "Track gain")
            definition.media_kind = "Sound"
            definition["NumberInputs"].value = 1
            definition["IsTimeWarp"].value = False
            aaf.dictionary.register_def(definition)
            aaf.dictionary.register_def(aaf.create.ParameterDef(AMPLITUDE, "ParameterDef_Amplitude", "Linear gain", "Rational"))
            aaf.dictionary.register_def(aaf.create.InterpolationDef(LINEAR, "LinearInterp", "Linear gain between points"))

            scene = aaf.create.CompositionMob("Track volume")
            aaf.content.mobs.append(scene)
            slot = scene.create_timeline_slot(edit_rate=48000)
            slot.name = "Volume ramp"
            sequence = aaf.create.Sequence(media_kind="Sound")
            sequence.components.extend([
                aaf.create.Filler("Sound", length=CLIP_START),
                master.create_source_clip(source.slot_id, start=SOURCE_IN, length=CLIP_LENGTH),
            ])
            sequence.length = CLIP_START + CLIP_LENGTH
            envelope = aaf.create.OperationGroup(MONO_GAIN, length=sequence.length, media_kind="Sound")
            envelope.segments.append(sequence)
            parameter = aaf.create.VaryingValue(AMPLITUDE, LINEAR)
            for position, gain in POINTS:
                parameter.add_keyframe(position, gain)
            envelope.parameters.append(parameter)
            slot.segment = envelope


def verify():
    with aaf2.open(str(OUTPUT)) as aaf:
        [composition] = aaf.content.compositionmobs()
        [slot] = composition.slots
        envelope = slot.segment
        assert envelope.operation.auid == MONO_GAIN and slot.edit_rate == 48000
        [parameter] = envelope.parameters
        assert parameter.parameterdef.auid == AMPLITUDE and parameter.interpolationdef.auid == LINEAR
        assert [(Fraction(point.time), Fraction(point.value)) for point in parameter.pointlist] == POINTS
        assert parameter.value_at(0.5) == 0.625
        [sequence] = envelope.segments
        gap, clip = sequence.components
        assert (gap.length, clip.start, clip.length) == (CLIP_START, SOURCE_IN, CLIP_LENGTH)
        print(f"pyaaf2 verified linear Amplitude points {POINTS}, midpoint 0.625, clip {CLIP_START}/{SOURCE_IN}/{CLIP_LENGTH} at 48 kHz")


if __name__ == "__main__":
    if "--check" not in sys.argv:
        generate()
    verify()
