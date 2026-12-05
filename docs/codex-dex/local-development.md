# Local development for Codex-Dex

## Linux without root: ALSA for the UI crate

A desktop Linux runner needs ALSA headers to build `soundcraft-ui-egui`. When
`libasound2-dev` is not installed and installing packages is not possible, use the
repository script. It downloads the Ubuntu `libasound2t64` runtime into the
gitignored `.agent/alsa` folder, extracts it, and writes a matching `alsa.pc`.
Nothing is installed outside the checkout.

```sh
eval "$(scripts/rootless-alsa.sh)"
pkg-config --libs alsa
cargo check -p soundcraft-ui-egui
cargo test -p soundcraft-ui-egui --lib
```

Requirements: `curl`, `dpkg-deb`, and `pkg-config`. `ALSA_VERSION` overrides the
package version (default `1.2.11-1build2`), and `ROOTLESS_ALSA_DIR` overrides the
unpack folder. The script exits without changes when the system already provides
ALSA development files. Delete `.agent/alsa` to reclaim the space.

## Checks for this inventory

Run the touched crates' tests and formatting from the repository root:

```sh
cargo +1.95.0 test -p soundcraft-engine --lib
cargo +1.95.0 test -p soundcraft-ui-egui --lib
cargo +1.95.0 clippy -p soundcraft-ui-egui --lib --no-deps
cargo +1.95.0 clippy -p soundcraft-engine --lib --no-deps
```

`cargo check -p soundcraft-ui-egui` must pass under the rootless setup above.
