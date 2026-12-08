# MIDI control surface feedback

In **Setup › MIDI › MIDI Control Surface**, bind the surface input and channel,
then choose its **Surface Feedback Output**. Choose **None** for an input-only
surface. A surface must support the open CC mapping to display or motorize the
fader positions.

Feedback uses CC 16–23 on the bound channel, matching the active strip bank and
its Volume or Pan mapping. Changing a software fader sends the quantized strip
position. The originating surface does not get its own move back, and echoing a
software update does not round the software fader to the MIDI step. The output
is optional, so older sessions keep their input-only behavior.

Device names are stored per surface. When moving a session to a different
machine, select a local output if the saved name is unavailable. The command
`setup.midi_surface` accepts `feedback_port` in each entry of `surfaces`.

This is the standard CC surface mapping, not a vendor-specific control protocol.
