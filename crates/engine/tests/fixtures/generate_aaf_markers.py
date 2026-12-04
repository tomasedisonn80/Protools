"""Generate and verify an original AAF containing two marker events and embedded PCM."""

from pathlib import Path
import struct
import sys
import tempfile
import wave

import aaf2


destination = Path(__file__).with_name("synthetic-timeline-markers.aaf")
expected = [
    (7, 0, "Pickup slate", "Camera A, take 3"),
    (11, 2, "Room tone", "Keep under the cut"),
]
if "--check" not in sys.argv:
    with tempfile.TemporaryDirectory() as temporary:
        audio = Path(temporary) / "Synthetic.wav"
        with wave.open(str(audio), "wb") as output:
            output.setparams((1, 2, 48000, 120, "NONE", "not compressed"))
            output.writeframes(struct.pack("<120h", *([8192] * 120)))
        with aaf2.open(str(destination), "w") as aaf:
            master = aaf.create.MasterMob("Generated audio")
            aaf.content.mobs.append(master)
            source_slot = master.import_audio_essence(str(audio))
            composition = aaf.create.CompositionMob("Original marker fixture")
            aaf.content.mobs.append(composition)
            clip = master.create_source_clip(source_slot.slot_id, length=120)
            audio_slot = composition.create_timeline_slot(edit_rate=48000)
            audio_slot.name = "Generated track"
            audio_slot.segment = clip
            mark_slot = aaf.create.EventMobSlot()
            mark_slot.edit_rate = 25
            mark_slot.slot_id = 2
            mark_slot.name = "Composition markers"
            sequence = aaf.create.Sequence(media_kind="DescriptiveMetadata")
            for position, length, name, comment in expected:
                mark = aaf.create.CommentMarker()
                mark["Position"].value = position
                mark["Comment"].value = name
                mark.length = length
                tag = aaf.create.TaggedValue()
                tag["Name"].value = "Comment"
                tag["Value"].value = comment
                mark["UserComments"].append(tag)
                sequence.components.append(mark)
            mark_slot.segment = sequence
            composition.slots.append(mark_slot)

with aaf2.open(str(destination), "r") as aaf:
    [composition] = aaf.content.compositionmobs()
    audio_slot, event_slot = composition.slots
    assert audio_slot.segment.length == 120
    assert event_slot.edit_rate == 25
    received = [
        (event["Position"].value, event.length, event["Comment"].value, event["UserComments"][0]["Value"].value)
        for event in event_slot.segment.components
    ]
    assert received == expected
    print(f"pyaaf2 independently verified {received!r} at 25 edit units per second and one 120-sample audio edit")
