# Linked Transport

Use **Window → Transport → Linked Transport** with two open native desktop sessions. Set the same sample rate, timecode frame rate including drop-frame numbering, and session start time on both sides. Choose a port and select **Lead Transport** on the controlling session. Copy its temporary pairing code and paste the code into the other session. Set the port there and select **Follow Transport**. After pairing, the leader's Play, Stop and Locate drive the follower. A follower does not relay its own transport commands back or start a recording.

Enable **Share Playback Selection** on both sessions to bring over the leader's timeline start and end. On a follower with Timeline and Edit Selection linked, this also sets the edit time range without selecting tracks or clips. Either session can turn sharing off. This leaves the follower's current range in place. **Unlink Transport** ends the connection, stops playback that the link controls on the follower, and restores independent control. Replacing the session also unlinks. A dropped link stops follower playback and reports the disconnect.

## Connection

The listener binds only to IPv4 loopback. Use the same port for two local processes. For two machines, use an authenticated, encrypted tunnel through a trusted connection to the leader. For example, from the follower machine, forward local port 9954 to loopback port 9954 on the leader with `ssh -N -L 9954:127.0.0.1:9954 user@leader-host`. Do not expose the forwarded protocol to the public network. The code is temporary, is not transmitted, and is invalidated after pairing. The tunnel protects the stream after authentication. The link never transfers media or sends arbitrary editing commands. This is a SoundCraft transport link, not a clock source, a shared editing service, or a proprietary protocol bridge.

Version 1 sends newline-delimited JSON frames, capped at 2,048 bytes. The follower initiates with `hello` carrying a version and random nonce. The leader replies with `challenge` carrying its nonce and a server proof. The follower's `authenticate` frame includes the client proof and the exact session timebase. Both proofs use Craft's HMAC-SHA256 challenge primitives over the two fresh nonces and the pairing code. After verifying the client, the leader either reports `clock_mismatch` or sends `state` snapshots with sample position, playing state, locate generation, and an optional playback range. Play, Stop and Locate changes publish immediately. Otherwise the leader sends fresh snapshots about every 40 ms. The follower locates on a new generation and corrects drift beyond a session frame. The link does not promise sample-synchronous audio or replace shared hardware clocking.

## Local Linux evidence

The tests use independent SoundCraft sessions and actual loopback TCP connections. They start playback at a nonzero sample on a timeline with a one-hour timecode origin, compare reported frames during playback, locate, stop and unlink. A second test checks playback selection bounds and receiver opt-out without touching the edit range. It also checks sender opt-out. A third rejects the wrong pairing code and a mismatched frame rate without starting the follower.

```sh
cargo test --locked -p soundcraft-ui-egui --lib -- linked_transport localization::tests
```
