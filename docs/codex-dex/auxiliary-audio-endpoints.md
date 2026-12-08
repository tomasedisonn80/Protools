# Auxiliary audio endpoints on Codex-Dex

In **Setup → Playback Engine**, keep the main **Input device** and **Output device** selected. Choose a distinct stereo **Auxiliary input device**, **Auxiliary output device**, or both, on the same host. Apply the playback settings, then choose **Create Auxiliary Audio Routes**. The route names match the selected devices.

- To record the auxiliary input, choose its named input on a stereo audio track, or choose its **L** or **R** subpath on a mono track. Arm the track and record as usual. The primary input remains available alongside it.
- To send audio to the auxiliary output, choose the same-named stereo bus as the track's output or send destination. That bus feeds the auxiliary device rather than the primary speakers. The primary device still plays the main mix.
- To reconnect, use **Reconnect audio device**. This uses the normal Playback Engine stop-and-reopen path. The named routes stay in the session, and the input reopens on the next record or monitor operation. A missing auxiliary device is reported separately. The app never substitutes the default device for it.

An auxiliary pair uses logical channels 33–34 (zero-based index 32). Each primary stream can use up to 32 channels when its auxiliary device is enabled. The auxiliary device must support stereo at the primary stream's nominal rate. A reserved pair or name that is already in use is rejected rather than overwritten. To bind a different device in the session, remove the old named I/O path first. Host device choices are local preferences, while the names and channel mappings are stored in the session. A differently named selected device does not automatically take over a saved auxiliary route.

These are separate device streams with a bounded buffer between them. The primary interface still drives the timeline and take length. Independently clocked devices can overrun or underrun that buffer over time. This feature does not provide hardware clock synchronization or guarantee sample alignment across devices.

For app automation, `ui.audio_device` accepts `aux_input` and `aux_output` as device names or null and reports their open status. `setup.io_auxiliary_routes` accepts optional `input` and `output` names and returns the current pair and its logical channel offset.

The Linux regression uses isolated ALSA virtual devices. Main and auxiliary playback are written to distinct PCM files while the recorder captures an original generated stereo signal from a third endpoint. It checks named routing, signal isolation, and reopening with the same bindings. It doesn't claim verification on a physical interface.
