# Network control surface on Codex-Dex

Open **Setup → MIDI → MIDI Control Surface**, then expand **Network Control Surface**. Enter the numeric IPv4 or IPv6 address and TCP port of a compatible surface, and choose **Connect network surface**. The app shows the identified device and the current bank. The surface can move between eight-channel banks and set individual faders. Fader changes made in the app are sent back to the surface. Blank strips in a short bank are reported as unassigned.

A stale fader message from a previous bank is ignored, even if the same strip number now points to a different track. On connection loss, the app reports the disconnect and keeps the current mixer levels. Choose **Connect network surface** again when the surface is available. Opening a different project disconnects the device. The connection is not saved in the session.

This backend uses an openly documented Open Sound Control message profile over a direct TCP connection to the chosen surface or simulator. It does not implement EUCON, auto-discovery, or general application commands. The stream is unencrypted, so use the selected device on a trusted control network.

## Surface profile version 1

The surface listens for TCP. Each packet starts with a signed 32-bit big-endian length (maximum 1,024 bytes), followed by one OSC 1.0 message. Addresses, type tags, and strings use null termination and zero padding to a four-byte boundary. Integers and floats are big-endian 32-bit values. Bundles are not used.

| Direction | OSC address and types | Arguments |
|---|---|---|
| App → surface | `/soundcraft/hello ,i` | Protocol version, currently 1 |
| Surface → app | `/soundcraft/device ,is` | Version 1, display name of the device |
| App → surface | `/soundcraft/bank ,iii` | Mapping generation, zero-based bank index, strip count |
| App → surface | `/soundcraft/strip ,iiisf` | Mapping generation, zero-based strip, present flag (0 or 1), track name, level in dB |
| Surface → app | `/soundcraft/page ,ii` | Current mapping generation, direction (-1 or +1) |
| Surface → app | `/soundcraft/fader ,iif` | Current mapping generation, zero-based strip, finite level in dB (-120 to +12) |

The app sends a bank announcement and all eight strip descriptions on identification, on a bank or track-mapping change, and when a visible fader's value changes. Surface input references the last announced generation. Skip fader writes for unassigned strips. A new bank or changed strip-to-track mapping receives a different generation.

The native control command `setup.network_surface` accepts `{"address":"127.0.0.1:50322"}` to connect or `{"address":null}` to disconnect. With an empty object it returns the connection state, device name, address, bank index, and any connection error.
