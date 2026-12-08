# ARA editor host bridge on Codex-Dex

The native CLAP host can bind an explicitly selected, trusted ARA 2 editor to a single audio clip. It provides random-access, read-only mono or stereo samples in both 32- and 64-bit floating-point formats. The plug-in receives source time separately from timeline placement and sees subsequent non-destructive bounds changes without a new source or modification identity. ARA archives are limited to 64 MiB and only restored against the same factory, archive format, source, and modification IDs.

This is the host bridge, not an end-user session workflow. The clip editor is not yet wired into the desktop, trim commands, project save/reopen, or timeline playback. The ARA view role does not install a playback renderer. DX-203 and DX-204 remain open.

## Reproduce the Linux host integration test

Use the published [ARA API headers at revision 65ec5c5](https://github.com/Celemony/ARA_API/tree/65ec5c43b943a48cb5446f448a0492db6af8534b) (Apache-2.0) and [CLAP headers at revision 29ffcc2](https://github.com/free-audio/clap/tree/29ffcc273be7c7c651f6c9953b99e69700e2387a) (MIT). Neither SDK is needed to build the app. No vendor editor or SDK implementation is redistributed. The C++ test plug-in is original to this repository and compiles against those headers.

```sh
SOUNDCRAFT_TEST_ARA_API=/path/to/ARA_API \
SOUNDCRAFT_TEST_CLAP_HEADERS=/path/to/clap/include \
cargo test --locked -p soundcraft-clap-host --test ara_bridge -- --ignored
```

The fixture uses the official C ABI to verify factory selection and lifetime, project-time versus source-time placement, and backwards and out-of-bounds access to independently generated stereo samples. It checks the exact original PCM after trimming. The fixture writes its test archive in reverse byte-range order. It then checks a fresh native document has no old editor state, rejects a truncated archive and an archive linked to a different source, and restores editor-owned test state when the linked IDs match. This verifies the bridge across library and document lifecycles. It does not verify a shipping editor GUI, audible processing, or a saved app project.
