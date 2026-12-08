# Tempo Sync on Codex-Dex

**Setup → MIDI → Tempo Sync** can follow an authorized local peer over Open Sound Control. This is an OSC follower, not an Ableton Link implementation. The peer controls playback position and rate from its musical beat. SoundCraft leaves the saved tempo map, track settings, and edit selection alone. Playback speed changes also change pitch.

1. Stop local playback and any other transport follower. Open **Tempo Sync**, choose an available UDP port on the same machine, and enter a shared key of 8–64 ASCII letters, digits, hyphens or underscores.
2. Choose **Follow tempo peer**. Start a compatible OSC sender using the same port and key. SoundCraft will report the peer tempo and start on the announced beat.
3. Choose **Disconnect tempo peer** to release transport control. If packets stop arriving, SoundCraft stops the playback it was following and restores normal speed. If you stop locally while the peer is running, the follower stays suspended until the peer stops and starts again. Opening a different project disconnects the peer.

SoundCraft listens only on loopback. It accepts one matching sender until its signal expires, rejects out-of-order sequence numbers, and stops following when a different clock mode or recording takes control. The key is local pairing information, not an encrypted network session.

## Pure Data peer

The included [original Pure Data patch](fixtures/tempo-peer.pd) is an independent metronome that sends 24 beat updates per quarter note. Launch it with your chosen port and key. This example includes one reproducible tempo change to test connectivity:

```sh
pd -nogui -noaudio -open docs/codex-dex/fixtures/tempo-peer.pd \
  -send 'dex-port 50323; dex-key symbol my-local-key; dex-automate bang'
```

Omit `dex-automate bang` for a steady peer. Send a number to the patch's `dex-bpm` receiver to set its tempo. In the app, configure the same port and key before sending. A local regression test runs the actual Pure Data process, lets it change tempo, and measures SoundCraft's rendered transport position against the peer's quarter-note phase.

## OSC profile

Send a plain OSC 1.0 UDP datagram (no TCP length prefix or OSC bundle) to `127.0.0.1` and the chosen port. The address is `/soundcraft/tempo/beat` and the type tags are `,isffi`. Values in order are:

- A nonnegative, increasing 32-bit sequence number.
- The shared key.
- Tempo in quarter notes per minute, between 25 and 400 BPM.
- Absolute quarter-note position (zero at the session origin, fractional beats allowed).
- Transport state, 1 for running or 0 for stopped.

Send updates every 20–50 ms while running. A peer should announce its first active beat immediately and maintain continuous beat position through a tempo change. A stop packet parks the follower, and a later running packet starts it at the newly announced beat. SoundCraft declares loss after 650 ms without an accepted update. It maps the peer's beat through the existing tempo map, uses bounded speed correction for small errors, and locates to the peer for larger errors.

For native app automation, `setup.tempo_sync` takes `{"port":50323,"token":"my-local-key"}`. Pass an empty object to report the status, or `{"port":null}` to disconnect.

## Local interoperability check

Run with a Pure Data executable on PATH, or select one with `SOUNDCRAFT_TEST_PD`:

```sh
cargo test --locked -p soundcraft-ui-egui --features pd-tempo-test --lib \
  pure_data_peer_changes_tempo_and_soundcraft_audio_keeps_the_same_beat_phase
```
