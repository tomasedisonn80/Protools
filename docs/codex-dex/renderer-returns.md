# Monitor and record renderer return feeds

A renderer return is a named renderer output patched to the audio input device selected in **Setup → Playback Engine**. Feed the renderer’s channels into consecutive capture inputs in the stated speaker order. Use a physical or driver loopback appropriate to the renderer and audio device. The renderer control connection does not carry PCM.

1. In **Window → Renderer**, expand **Renderer Return Feeds**. Choose **New Return Feed**, enter a name, select the channel format, and set **First Device Input**. For example, stereo on device inputs 2–3 starts at 2, and 5.1 on inputs 5–10 starts at 5.
2. Save the feed and select an audio track of the same channel format. Choose the named feed under **Renderer Return Input** or from the track’s input selector. Assignment turns on input monitoring. Each track can have its own return, even while both feeds are live.
3. Clear **Return Feed Online** to silence that feed without removing its assignment. Turn it back on to resume monitoring on the same tracks. An incomplete device channel span stays silent rather than wrapping around to other inputs.

For recording, arm the return track as usual. A take uses the exact device channel span for its feed. Recording refuses offline feeds or incomplete device mappings, and return assignments cannot be changed during recording. Monitor off to hear the recorded track edit. Feed names, formats, physical input mappings, online states, and track subscriptions are saved with the session.

## Linux verification

The callback fixture supplies two stereo channels and six 5.1 channels, separated by other active fixture channels. It verifies frame-by-frame timing and speaker order on separate print buses using the real input-ring and playback path. Switching the stereo return offline silences only that track without detaching it. The next enabled block resumes on the same input, and shortening the fixture device silences the incomplete 5.1 feed without disturbing stereo. The fixture uses generated PCM, so it does not claim validation of external renderer hardware.

```sh
cargo test --locked -p soundcraft-playback --features test-support --lib renderer_returns_deliver
cargo test --locked -p soundcraft-ui-egui --lib renderer_return_panel
cargo test --locked -p soundcraft-engine --lib renderer_return_profiles
```
