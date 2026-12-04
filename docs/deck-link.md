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

## Take an external machine offline

In **Playback Engine**, **Serial deck online** and **MIDI Machine Control
output online** enable the two machines independently. Turning off the serial
deck ends an active Follow connection and blocks new deck commands. Turning
off MMC blocks messages to its configured output. Each machine keeps its
configuration, and changing one switch leaves the other switch in place.
Use `setup.external_machine_endpoints` with `serial` or `mmc` set to true or
false to control the same switches.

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

## Rehearse a layback

Select an edit range and enter comma-separated **Deck monitor channels** such
as `1, 3`. Select **Rehearse selected range**. Both transports move to the
start using the playback handshake. The deck monitors only the chosen inputs
until the exclusive end of the range and then stops monitoring. The local
transport plays the same bounded interval. The rehearsal preserves the edit
range and does not arm channels or record. Unaligned bounds are moved inward
to full timecode frames.

Use `transport.deck_rehearse` with `device`, `channels` (an array of channel
numbers from 1 through 64), and optional `start` and `end` positions. Omit the
bounds to use the edit selection. The command reports the aligned bounds and
selected channels.

## Follow a deck

Turn on **Follow deck transport** to let the selected device start and stop
local playback. The deck must acknowledge the connection first. Turning the
option off immediately restores local transport control and closes the serial
connection. Opening another session also restores local control. Remote
Play and Stop apply to playback and leave local recording alone.

Use `setup.deck_transport_role` with `role: "remote"` and `device` to connect,
or `role: "local"` to disconnect. Omit `role` to read the current state.

**Ignore remote record-arm** is on by default. Turn it off while following a
deck to let incoming arm and disarm requests change local record enables on
the tracks mapped in the active deck channel profile. Unmapped channels are
ignored. Local record enables remain available with either setting. A remote
arm request leaves transport in place and never starts a recording. Returning
to local control restores the protection.

Use `setup.deck_remote_arm` with `ignore: true` to protect local record enables
or `ignore: false` to accept mapped arming while following a deck. Omit
`ignore` to read the current setting.

## Record a remote Auto Edit

With **Follow deck transport** active, turn on **Allow remote Auto Edit** and
record-enable the local tracks that should take part. The controller sends an
in mark, an exclusive out mark, then `PERFORM`. The transport records the
bounded interval on those tracks. It uses the session timecode rate and origin
and leaves the local edit selection in place. Invalid, reversed, missing and
already used ranges create no take. Turning off the option or leaving Follow
discards pending marks.

Use `setup.deck_auto_edit` with `enabled: true` to accept requests or
`enabled: false` to disable them. Omit `enabled` to read the setting and the
state of the marks.

## Arm mapped deck channels

Under **Deck channel arming**, enter a profile name and map each local track
to its deck channel. Choose the active profile, select the tracks in the edit
or mix window, then choose **Arm selected tracks on deck** or **Disarm selected
tracks on deck**. The session saves its profiles and active selection. An arm
or disarm operation requires a mapping for every selected track. Only those
mapped deck channels change. The local record enables and both transports
stay in place.

Use `setup.deck_channel_profile` with `name`, `track`, and `channel` to set one
mapping. Use a null channel to remove it. In a separate call, pass `select` to
choose the profile. Send `transport.deck_arm` with `device`, `tracks` and
`value` set to true for arm or false for disarm. Omit the tracks to use the
current track selection. Poll `transport.deck_status` for acknowledgment.

## Wire protocol

This protocol defines a SoundCraft deck adapter or emulator. A bridge for
another deck protocol must translate these messages. Use a dedicated serial
device with raw ASCII, 38,400 baud, 8 data bits, no parity, one stop bit and no
flow control. Configure both ends for the same timecode rate. Each line ends
with one line feed. Replies occupy at most 32 bytes including their terminator.

| Direction | Line | Meaning |
| --- | --- | --- |
| Controller → deck | `CUE HH:MM:SS:FF` | Move to the full-frame position within the current timecode day. Use a semicolon before frames at a drop-frame rate. |
| Controller → deck | `WHERE` | Report the current stopped position using the same acknowledgment and position replies as cue. |
| Controller → deck | `PLAY` | Start playback from the confirmed stopped frame and reply `ACK` on acceptance or `REJECT`. |
| Controller → deck | `REHEARSE HH:MM:SS:FF MASK` | Monitor the chosen input channels from the confirmed stopped frame up to the exclusive end label. The 16-digit hexadecimal mask has channel 1 at its least significant bit. Reply `ACK` on acceptance or `REJECT`. The deck stops monitoring at the bound and leaves its recorded medium unchanged. |
| Controller → deck | `FOLLOW` | Open a remote transport connection. Reply `ACK` before sending any remote commands. |
| Controller → deck | `UNFOLLOW` | End the remote transport connection. No reply is required. |
| Controller → deck | `ARM VALUE MASK` | Set record enables on the masked channels only. Use `1` to arm or `0` to disarm. The 16-digit hexadecimal mask uses channel 1 at its least significant bit. Leave all unmasked channels unchanged and reply `ACK` or `REJECT`. |
| Deck → controller | `PLAY` / `STOP` | Start or stop local playback during an acknowledged Follow connection. |
| Deck → controller | `ARM VALUE MASK` | Request local record enables on mapped channels during an acknowledged Follow connection. The controller honors the request only when its remote record-arm protection is off. |
| Deck → controller | `IN HH:MM:SS:FF` / `OUT HH:MM:SS:FF` | Set a fresh local Auto Edit in mark and exclusive out mark. The out mark must follow the in mark within the session timeline. |
| Deck → controller | `PERFORM` | Use a fresh, valid pair of marks once to record the opted-in local Auto Edit. |
| Deck → controller | `ACK` | The deck accepted the target. |
| Deck → controller | `POSITION HH:MM:SS:FF` | The actual position after the cue. It may differ from the target. |
| Deck → controller | `REJECT` | The deck refused the cue or failed to reach a reportable position. This can replace either reply. |

The controller sends one operation at a time and requires acknowledgment before
accepting a position. It times out after eight seconds and sends no automatic
retries. A Follow connection can remain idle. The controller closes it on
request and limits incomplete command lines to one second. The receiving
device must implement cue and position reporting without starting playback.
Arming changes channel enable flags. An accepted Auto Edit is recorded locally.
