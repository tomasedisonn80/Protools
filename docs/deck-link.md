# Serial deck cue

In **Playback Engine → External deck**, enter the path of a serial device that
implements the protocol below and select **Cue deck to insertion**. The engine
reports the requested timecode and the timecode returned by the deck. Cueing
leaves the local selection and transport in place.

The engine exposes the same operation as `transport.deck_locate` with
`{"device":"/dev/ttyUSB0","at":96000}`. Omitting `at` uses the edit insertion.
The command converts the session position to absolute timecode at the session
rate, including the session timecode start. It returns a pending state promptly.
Poll `transport.deck_status` on the same running engine for completion. A reply
includes the requested label and, on success, the confirmed deck position. A
failed reply records whether the device acknowledged the cue before the failure.

## Cue before an edit

Set **Deck servo preroll (frames)** for the selected device and select **Cue deck
before edit**. The cue applies the local preroll, when
enabled, and the configured number of extra servo frames. Each serial device
path has its own setting for the running application. The edit range and the
local preroll setting stay in place.

Use `setup.deck_servo_preroll` with `device` and `frames` to set the offset,
then call `transport.deck_preroll` with `device` and an optional `at` edit
position. Omitting `frames` reads the device setting. The reply reports the
original edit position, local preroll in samples, deck preroll in frames, and
resulting cue label. The deck receives the same locate-only wire command.

## Synchronized playback

Choose **DAW cursor** or **Deck position** under **Playback starts from**, then
select **Synchronize deck playback**. The local transport must be stopped and
online MIDI Timecode disabled. With the cursor leading, SoundCraft cues the
deck to the cursor and checks its reported position. With the deck leading,
SoundCraft reads its stopped position. The live transport host moves to the
confirmed frame before sending the play command. It waits for the deck's play
acknowledgment before starting local playback. This procedure aligns the start
frame. Ongoing clock lock requires an external timing reference.

Use `transport.deck_play` with `device` and `leader` set to `cursor` or `deck`.
The cursor role accepts an optional `at` position. Poll `transport.deck_status`
to observe the handshake on the running transport host.

## Wire protocol

This protocol defines a SoundCraft deck adapter or emulator. A bridge for
another deck protocol must translate these messages. Use a dedicated serial
device with raw ASCII, 38,400 baud, 8 data bits, no parity, one stop bit and no
flow control. Configure both ends for the same timecode rate. Each line ends
with one line feed and occupies at most 32 bytes including its terminator.

| Direction | Line | Meaning |
| --- | --- | --- |
| Controller → deck | `CUE HH:MM:SS:FF` | Move to the full-frame position within the current timecode day. Use a semicolon before frames at a drop-frame rate. |
| Controller → deck | `WHERE` | Report the current stopped position using the same acknowledgment and position replies as cue. |
| Controller → deck | `PLAY` | Start playback from the confirmed stopped frame and reply `ACK` on acceptance or `REJECT`. |
| Deck → controller | `ACK` | The deck accepted the target. |
| Deck → controller | `POSITION HH:MM:SS:FF` | The actual position after the cue. It may differ from the target. |
| Deck → controller | `REJECT` | The deck refused the cue or failed to reach a reportable position. This can replace either reply. |

The controller sends one operation at a time and requires acknowledgment before
accepting a position. It times out after eight seconds and sends no automatic
retries. The receiving device must implement cue and position reporting without
starting playback. No command in this protocol arms a channel or records.
