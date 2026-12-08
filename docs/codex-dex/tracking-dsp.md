# Tracking DSP

In **Setup → Playback Engine → Tracking DSP**, enable **Request DSP for Armed or Monitored Tracks**. With a compatible prepared backend, arming or enabling input monitoring on an eligible audio track activates its DSP inserts. Host-only inserts on that track are bypassed for the mode. Disarming the track and turning off input monitoring returns it to its unchanged host insert chain, including any bypasses it had before. To keep a selected path on the host, enable **Keep [track name] on Host Processing**.

Availability is separate from the session setting. If the selected backend is missing or cannot prepare a compatible insert, the track keeps its host processing. An ordinary desktop build without an installed vendor adapter reports the backend as unavailable. The Linux regression uses an instrumented adapter, not a hardware DSP device. Offline renders do not use tracking DSP.

The insert chooser marks effects that can run on both the host and the selected backend with **DSP**. The check uses the destination strip's channel count and does not load the effect or reserve DSP resources. Enable **DSP-capable only** to choose from compatible effects without losing the ordinary chooser. On an armed or monitored track using tracking DSP, the compatible insert is prepared on the selected backend. On other tracks the same effect runs on the host. A compatibility badge is not a promise of free capacity.

Tracking DSP follows enabled program bus outputs and sends to compatible auxiliary or folder returns. A host-pinned path or a path without an allocated DSP processor stops propagation. Returns that inherit DSP revert to their host inserts when their last upstream DSP source leaves the mode. Sidechains do not propagate the mode.

The mixer marks a directly enabled insert with **DSP**, an inherited one with **DSP+**, and an insert bypassed because capacity is exhausted with **DSP!**. The tooltip and accessible insert value spell out the reason. When a backend reports a fixed slot budget, armed or monitored tracks get priority over inherited paths. Capacity-bypassed inserts resume when a slot becomes available. The session's insert assignment, user bypass setting, and audio routing do not change.

The adapter interface prepares processors on the control thread and transfers ready instances and their allocation states with the session snapshot to the audio callback. It currently covers main-path inserts without sidechains, auxiliary outputs, decoded media or mono-to-stereo widening.

When the backend also reports route limits, sends and outputs have independent budgets. Armed or monitored paths get priority over inherited returns. Within a path, outputs are allocated in route order, primary first, and sends are allocated by slot. Only assigned, enabled sends and valid outputs on DSP-active tracks count. An assigned send still holds capacity while muted so its mute automation can bring it back into the mix. A denied route emits no audio and cannot pass DSP mode to its destination. It remains assigned in the session and resumes automatically when capacity returns. The **DSP!** indicator on the affected send or output selector explains the failure and names the saved destination, including a denied secondary output when the primary is still working.

The callback test routes an original pulse through a gain insert and a host-only phase inverter. A fixture DSP gain marks actual backend processing with a distinct level. A separate auxiliary track stays pinned to the host and produces a real reverb tail. The test checks the host signal before and after arming, saved insert bypasses, observable DSP work, and ordinary host processing when the instrumented backend is unavailable. A second callback test drives the downstream gain on the adapter, reduces capacity to bypass it, restores capacity, and checks that disarming frees both DSP paths. An independent signal on the unrelated track does not change. The mixer test checks the three distinct accessible insert states.

A third callback test negotiates independent send and output limits, checks isolated destination PCM and the affected send peak, then restores the two budgets one at a time. A denied fanout leaves the primary output working and keeps its return on the host until the binding resumes. A desktop test verifies the reason and destination on both controls before recovery and the original destination labels afterward.

```sh
cargo test --locked -p soundcraft-playback --features test-support --lib tracking_dsp
cargo test --locked -p soundcraft-ui-egui --lib -- tracking_dsp dsp_catalog
```
