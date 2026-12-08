# Inline hardware inserts

Choose **Hardware Insert…** from an insert slot on a mono or stereo audio track. Enter the first physical send channel, the first physical return channel, and the measured round-trip latency in session samples. For a stereo track, each assignment uses two consecutive channels. Each track supports one hardware loop. Give each loop its own send and return channels. Output channels used by the main monitor, ordinary hardware sends, an audition path, or linear timecode cannot also be used for an insert.

Patch the assigned outputs through the external processor and back to the assigned inputs. Use an interface that exposes both sets of channels. Reconnect audio from Playback Engine if the currently open streams do not have enough channels. Start with the interface's direct monitoring disabled for the returns so it does not add a second path around the mixer.

During playback, the slot sends audio from its place in the insert chain and replaces it with the captured return. The next insert processes the return, not a mixture of the dry and returned signals. The slot shows its saved channels and samples, and whether the loop is available. A missing channel range is silent while the assignment remains saved. Bypassing the slot restores the dry path. Offline renders bypass the hardware loop. Use realtime playback and capture to print the external processor. Tracking DSP mode also bypasses this host-side loop.

Measure from a pulse on the chosen path with the device, sample rate, and buffers you intend to use. Enter a separate round-trip sample count for each loop. Delay compensation uses these counts to align tracks. It does not add the entered delay a second time to the hardware signal, and it does not calibrate the hardware automatically.

## Linux evidence

The callback fixture captures dedicated physical output channels, models two cables with independent delay and attenuation, and feeds their outputs into the same input ring used by native capture. It checks the return reaches the later phase-invert insert, that there is no dry duplicate, and that saving and reopening preserves the channel assignment and latency. A missing return channel silences the loop rather than wrapping to another input.

With compensation off, the two pulses arrive at their different cable delays. With it on, the earlier path receives only the differential delay and both pulses reach the mix at the same sample. The desktop test checks the saved binding and availability text. The Linux environment has no attached physical audio interface, so the evidence is for the native callback and instrumented cables, not a specific device.

```sh
cargo test --locked -p soundcraft-playback --features test-support --lib hardware_insert
cargo test --locked -p soundcraft-ui-egui --lib -- hardware_insert localization::tests
```
