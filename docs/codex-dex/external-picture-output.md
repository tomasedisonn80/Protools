# External picture output on Codex-Dex

The native Video window can send the active timeline picture to a separate software monitor. The desktop viewer and the external monitor have separate color settings. Output follows the project's picture playhead and offsets even with the Video window closed.

1. Start a compatible monitor receiver on the same machine. For example, from the repository run `cargo run --locked -p soundcraft-video --example picture_monitor -- 127.0.0.1:50321`.
2. Open **Window → Video**, then **External Picture Output**. Enter the receiver's address, choose **Connect picture monitor**, and play the session.
3. In **External picture color space**, choose **sRGB** or **Display P3**. The separate **Viewing color space** control still governs only the desktop viewer. Choose **Disconnect picture monitor** to stop sending.

The example receiver reports mode and color space on stderr and writes raw RGBA to stdout. Redirect stdout to a file, or pipe it to a raw-video consumer configured for the negotiated dimensions and nominal rate. For instance, a known 640×360, 24 fps sRGB source can be viewed with:

```sh
cargo run --locked -p soundcraft-video --example picture_monitor -- 127.0.0.1:50321 \
  | ffplay -f rawvideo -pixel_format rgba -video_size 640x360 -framerate 24 -i -
```

A receiver must accept the negotiated format before receiving pixels. The app preserves the source's display aspect, limits the output to 1920×1080, and negotiates on a change of raster, nominal frame rate, or color space. The sample receiver can consume color changes on the same connection, and raw consumers must interpret those pixels in the negotiated color space. The example cannot switch the dimensions of an existing raw pipe. If a receiver goes away during playback, the app keeps playing and reconnects to the selected address. A slow receiver can skip superseded pictures. The embedded source frame indices and timestamps let the receiver detect gaps and transport seeks.

The output is opt-in, uses loopback only, and clears when a different project opens. The transport carries picture only. It does not control a capture card, genlock, or monitor calibration.

## Receiver protocol

The version 1 wire format uses TCP and network byte order. A mode proposal consists of ASCII `SCV1`, four unsigned 32-bit values (width, height, rate numerator, and rate denominator), and a color byte (0 for sRGB or 1 for Display P3). The receiver replies with ACK 6 or NAK 21. After the mode is acknowledged, a frame consists of ASCII `F`, an unsigned 64-bit source-frame index, a 64-bit IEEE-754 source presentation time in seconds, and exactly width × height × 4 bytes of RGBA. The receiver ACKs each complete frame. A new mode proposal can appear between frames. Stream EOF or a timeout cancels the connection and the sender can re-propose the mode on a fresh connection. The Rust receiver API is in `soundcraft_video::output`.

The app control command `video.external_output` reports the negotiated mode and status. Set `{"address":"127.0.0.1:50321","space":"display_p3"}` to enable output, or pass `{"address":null}` to disconnect.
