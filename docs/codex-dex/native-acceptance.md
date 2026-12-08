# Remaining native acceptance checks

The [parity inventory](parity.md) and [verification log](verification.md) are the source of truth. The ten rows below remain open. Existing tests for interchange formats and software fallbacks do not count as native acceptance.

| Workflows | Input needed for the next acceptance run | What the test must demonstrate |
| --- | --- | --- |
| DX-200, DX-201 · PTX | A permitted PTX specification or session interface, a permitted authored fixture with known properties, and an authorized reference reader for exported files. | Read editable tracks, clip boundaries, media links and basic mixer state. Open the written PTX in the reference reader and verify its tracks and linked audio. An AAF import is not a PTX test. |
| DX-202 · AAX | A permitted host-side interface, a permitted test insert and any signing or tooling it needs. | Discover and load the insert, confirm a known signal transform, then save and reopen the session and confirm its state is restored. |
| DX-333, DX-711 · REX | A permitted native REX reader callable from Linux and a permitted fixture with known slices and hard boundaries. | Import native slices in order at the project tempo. Enable and disable fades and compare their shape and exact slice starts. The [cue-marked WAVE tests](sliced-wave-loops.md) exercise the downstream behavior only. |
| DX-424, DX-425, DX-843 · MPEG-H | A permitted backend for the chosen production profile and an independent profile validator. Import also needs a permitted master and a decoder or interface that exposes per-element media and positions. | Validate an exported object scene independently. Recover editable bed and object identities, audio and positions. Verify that either language can be selected independently while the shared bed remains unchanged. The [ADM tests](adm-language-programmes.md) establish that behavior for BW64, not MPEG-H. |
| DX-426 · Audio Vivid | A permitted production backend and a compatible deliverable specification and validation workflow. | Export a generated scene with two distinguishable objects and validate both the encoded media and the defined object metadata. |
| DX-790 · GPU picture processing | A Linux environment with a Vulkan driver and an accessible hardware-backed GPU. | Run the [hardware test](picture-processing.md#local-linux-checks) on the production adapter path and compare the accelerated and software frames and timestamps. |

## Linux dependency check

On 2026-12-08 the GPU test stopped during production adapter selection with `No compatible picture GPU is available`. This environment exposed none of `/dev/dri`, `/dev/dxg`, or `/dev/nvidia0`. Software and CPU Vulkan results remain separate evidence. Neither exercises a hardware GPU.

The public Ittiam encoder documentation describes a Linux CLI for Low Complexity Profile channel and object encoding into MHAS, MHA1 or MHM1. That is a candidate to evaluate, not a confirmed production or validation backend. Its additional terms restrict use to appropriately authorized purposes. The public decoder CLI documents rendered PCM output, which by itself cannot restore editable isolated elements. No native MPEG-H encoding or decoding acceptance test ran on this workspace. [Encoder documentation](https://github.com/ittiam-systems/libmpeghe) · [Additional terms](https://github.com/ittiam-systems/libmpeghe/blob/main/LICENSE2) · [Decoder documentation](https://github.com/ittiam-systems/libmpegh)
