# Hardware sample clock on Codex-Dex

On Linux, **Setup → Playback Engine → Hardware Sample Clock** can read and change the clock controls exposed by a supported ALSA device. This is separate from the local playback-rate override. It does not resample the project or change its saved tempo or sample rate.

Use the device's manual and ALSA control list (for example, `amixer -D hw:2 controls` and `amixer -D hw:2 cget numid=...`) to identify its controls. Enter an ALSA control device and configure either or both groups:

- **Clock reference.** Enter the numeric ID of the enumerated source control, its internal and external enum values, and the ID of a Boolean reference-lock control. Optionally provide the ID of the integer measured-rate control if the driver exposes one. Choose **Connect clock controls**, then **Use External Clock** or **Use Internal Clock**. The display distinguishes waiting, locked, lost, and unavailable. The measured-rate display comes from the driver and is shown only while locked.
- **Word Clock output.** Enter the numeric IDs of a Boolean output switch and a writable integer rate control in Hz. After connecting, select **Enable Word Clock Output**. The device is set to the current project rate and read back. A project-rate change does not silently change the hardware. Use **Match Word Clock to Project Rate** to apply it explicitly. Turn off the output before disconnecting the controls if the hardware should stop generating clock. Disconnecting does not reset the device's settings.

This adapter uses the first value of each configured ALSA control. It does not guess a manufacturer's control IDs or infer lock from an open audio stream. Devices that do not expose the required control types are not supported by this profile. Device profiles are configured per running app and are not written into sessions.

The app control command `setup.sample_clock_device` reports the profile, actual driver status, whether a change is pending, and any error. Configure a profile first, for example:

```json
{"profile":{"card":"hw:2","reference":{"source":13,"internal":0,"external":1,"locked":14,"measured_rate":15},"word_clock":{"enabled":16,"rate":17}}}
```

Those IDs are illustrative. Send `{"source":"external"}`, `{"source":"internal"}`, or `{"word_clock":true}` / `{"word_clock":false}` as a separate operation. A null profile disconnects the controls. Hardware changes run on the background setup worker and are refused during recording.

The Linux fixtures use an original ALSA external-control test module. A separately generated sampled input supplies a clock edge train, and the module measures that input to report lock and rate. A separate receiver counts rising edges on the virtual Word Clock output. The tests measure 48 and 96 kHz output, see no edges after disabling it, and test loss of external lock. These are instrumented driver-path tests, not electrical or vendor-hardware certification.
