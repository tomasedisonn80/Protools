# Tracking DSP

In **Setup → Playback Engine → Tracking DSP**, enable **Request DSP for Armed or Monitored Tracks**. With a compatible prepared backend, arming or enabling input monitoring on an eligible audio track activates its DSP inserts. Host-only inserts on that track are bypassed for the mode. Disarming the track and turning off input monitoring returns it to its unchanged host insert chain, including any bypasses it had before. To keep a selected path on the host, enable **Keep [track name] on Host Processing**.

Availability is separate from the session setting. If the selected backend is missing or cannot prepare a compatible insert, the track keeps its host processing. An ordinary desktop build without an installed vendor adapter reports the backend as unavailable. The Linux regression uses an instrumented adapter, not a hardware DSP device. Offline renders do not use tracking DSP.

The adapter interface prepares processors on the control thread and transfers ready instances to the audio callback. It currently covers main-path inserts without sidechains, auxiliary outputs, decoded media or mono-to-stereo widening. It does not propagate mode to downstream paths or report individual send or output capacity.

The callback test routes an original pulse through a gain insert and a host-only phase inverter. A fixture DSP gain marks actual backend processing with a distinct level. A separate auxiliary track stays pinned to the host and produces a real reverb tail. The test checks the host signal before and after arming, saved insert bypasses, observable DSP work, and ordinary host processing when the instrumented backend is unavailable.

```sh
cargo test --locked -p soundcraft-playback --features test-support --lib tracking_dsp
cargo test --locked -p soundcraft-ui-egui --lib tracking_dsp
```
