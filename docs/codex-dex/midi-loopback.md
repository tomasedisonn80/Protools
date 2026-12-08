# Local virtual MIDI outputs

A local peer can receive SoundCraft MIDI over UDP without an ALSA sequencer or a physical MIDI cable. The native output worker opens the endpoint only on IPv4 loopback. It never sends network MIDI to an external address. This is a small SoundCraft loopback protocol, not RTP-MIDI.

## Connect a peer

1. Start a receiver bound to `127.0.0.1` on an unused UDP port.
2. In a track's **MIDI Program Output** dialog, type `loop-midi:PORT` into **MIDI Output Port** and choose the channel. The track sends its authored notes and releases on that channel. An ordinary native port name still uses the system MIDI backend.
3. To send clock, choose **Setup → MIDI → MIDI Beat Clock**. Enter up to four destinations and a sample offset for each, then select **Apply Beat Clock Routes**. Clear one destination row and apply to remove it. A retained destination keeps its connection and transport generation.

The sender uses one UDP datagram per MIDI message. Every datagram begins with four ASCII bytes `SCM1`, followed immediately by one complete MIDI message. There is no running status across datagrams. Clock bytes are the usual one-byte MIDI messages. Channel messages have their normal two- or three-byte payloads. The output worker sends each datagram at its scheduled playback time. The receiver should timestamp arrival if measuring timing. The protocol does not acknowledge packets or claim that an inactive receiver is present.

This minimal receiver prints the payloads in hexadecimal while you play:

```python
import socket

with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as peer:
    peer.bind(("127.0.0.1", 9958))
    while True:
        packet, _ = peer.recvfrom(64)
        if packet.startswith(b"SCM1") and len(packet) > 4:
            print(packet[4:].hex(" "), flush=True)
```

## Linux evidence

The native playback callback schedules a test clip through the output worker to an actual local UDP receiver. The receiver gets its note-on and note-off on channel 6. A second socket gets nothing from the track. A clock test observes two actual receiver arrival times using independent sample offsets. It removes the first endpoint while playing and verifies that the remaining endpoint keeps sending clock without Stop, Start, or Continue. The tests do not claim ALSA sequencer interoperability on this runner.

```sh
cargo test --locked -p soundcraft-playback --features test-support --lib midi_loopback
cargo test --locked -p soundcraft-ui-egui --lib -- midi_loopback localization::tests
```
