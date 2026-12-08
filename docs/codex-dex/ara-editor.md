# Integrated ARA audio editing on Codex-Dex

Right-click an audio clip and choose **Integrated Audio Editor**, then select a trusted installed ARA-capable CLAP plug-in. The native editor follows the selected clip's timeline placement and source offset as you trim it. It reads the original media without rewriting it. The editor supports linked mono or stereo clips at the project sample rate. Stretched and warped clips are not supported.

When the editor changes the modification, SoundCraft stores its ARA archive with the clip and its linked source. Save normally, reopen the project, and choose the same editor to resume. Opening the project does not load an editor automatically. Session files store an installed plug-in's identifier, not a path to a binary.

Use **Integrated Audio Editor → Audition Integrated Edit** from the linked clip to hear the modification. A separate ARA playback renderer sends the clip to the audition output without starting transport. This supports up to 30 seconds per audition, with a matching channel layout and no uncompensated render latency. Ordinary timeline playback remains dry. The archive is limited to 64 MiB and is restored only for the matching editor factory, archive type, source and modification.

On the desktop control channel, use `clip.ara_editor` with `{clip, plugin}` to open, or with `{action: "status" | "audition" | "capture" | "close"}` for an open editor. If you omit the clip, opening uses the sole selected clip. If you omit the plug-in, opening prefers the saved editor, then falls back to the sole installed compatible editor.

## Reproduce the Linux verification

Use the published [ARA API headers at revision 65ec5c5](https://github.com/Celemony/ARA_API/tree/65ec5c43b943a48cb5446f448a0492db6af8534b) (Apache-2.0) and [CLAP headers at revision 29ffcc2](https://github.com/free-audio/clap/tree/29ffcc273be7c7c651f6c9953b99e69700e2387a) (MIT). Neither SDK is needed to build the app. The original test plug-in compiles against those headers and is not a shipping editor. The desktop test also needs the X11 development headers and a running display such as Xvfb.

```sh
export SOUNDCRAFT_TEST_ARA_API=/path/to/ARA_API
export SOUNDCRAFT_TEST_CLAP_HEADERS=/path/to/clap/include
cargo test --locked -p soundcraft-clap-host --test ara_bridge -- --ignored
xvfb-run -a cargo test --locked -p soundcraft-ui-egui --test ara_editor -- --ignored
```

Set `SOUNDCRAFT_TEST_X11_HEADERS` if the X11 headers are not on the compiler's default include path. The host test checks the published ABI, backwards and out-of-bounds PCM reads, archive errors, and matching persistent IDs. The desktop test opens a native X11 editor, applies a trim through an ordinary edit command, and checks the new source offset and placement as independently observed by the plug-in. It sends a keyboard event to the editor to halve the gain, then verifies the exact edited stereo samples through SoundCraft's Linux playback callback before and after reopening a real project. The original source identifier, decoded samples and WAV bytes stay unchanged.
