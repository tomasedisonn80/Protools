# Picture processing on Codex-Dex

In the Video window or **Preferences → Operation → Video**, turn **Enable GPU Processing** on to prefer native GPU picture processing. Turn it off to use the software pixel converter. The preference is local to the app and doesn't alter the project or its video files.

The accelerated path converts the decoded Y′CbCr preview planes into RGBA using a native Vulkan, Metal, or Direct3D 12 compute device. It supports the app's H.264, HEVC, ProRes and DNx preview paths at both preview qualities. Codec decoding, presentation timestamps, output raster fitting and the external picture monitor stay on their existing paths. This is GPU pixel conversion, not hardware codec decoding.

The Video window reports the active GPU or explains the software fallback. No suitable adapter, an unsupported codec or raster, or a driver failure leaves software picture playback available. A CPU Vulkan device is not reported as a GPU. If the device becomes available later, switch the preference off and back on to probe it again.

The desktop control command `video.processing_backend` takes `{"accelerated": true}` or `{"accelerated": false}`. With no arguments it reports the requested setting, effective backend and fallback reason when available.

## Local Linux checks

With a Vulkan CPU driver such as Mesa Lavapipe as the only visible Vulkan device, run:

```sh
cargo test --locked -p soundcraft-ui-egui --lib video_track:: -- \
  --include-ignored --skip hardware_picture_processing_matches_the_reference
```

The test uses the original H.264 generator and complete software and compute preview paths. It checks every RGBA byte as well as frame index and timestamp at each seek, in both Full and Draft quality. Separate shader tests check odd rasters, padded and short planes, subsampling, and both ranges of BT.601 and BT.709. An additional test confirms that production adapter discovery rejects CPU-only Vulkan and the Video window keeps producing software frames.

On Linux with a working Vulkan hardware driver and accessible GPU device, the hardware acceptance check is:

```sh
cargo test --locked -p soundcraft-ui-egui --lib hardware_picture_processing_matches_the_reference -- --ignored
```

The hardware test requires the production GPU selection path. It does not accept a CPU Vulkan driver. DX-790 remains open until this check passes on suitable Linux hardware.
