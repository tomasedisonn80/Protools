# Pro Tools session interchange

The desktop can open a supported `.ptx` session as a separate editable document. **File → Open Session** accepts PTX. Save the result as a new SoundCraft project to retain edits. The original `.ptx` and its media are unchanged. **File → Export → Session as Pro Tools (PTX)** writes a `.ptx`, linked audio and a conversion report under a new project folder. It never replaces an existing folder or changes the SoundCraft document that is open.

Install the separate MIT-licensed [ptx-session-kit](https://github.com/knobmob/ptx-session-kit/tree/294c59a6f9a13826a1374f5b1e441f28e2f1d968) command-line tool and set `SOUNDCRAFT_PTX_CONVERTER` to the absolute path of `ptxconv` before launching SoundCraft. The converter is not bundled. It runs in strict mode, which rejects unsupported features that could otherwise be lost. Where the converter approximates a supported feature, see `translation_report` in the command result or the saved `*.ptx_convert.json` on export. Treat this as interchange for the supported subset. It is not a replacement for Pro Tools save, and it does not promise preservation of format-specific extensions or AAX state. Use a converter you trust and only open files whose linked media you want it to read. File-scoped automation does not run the converter.

The same operations are available as `session.open` and `file.export_ptx`. Pass a `path` for either command. The export path must end in `.ptx` and its immediate parent folder must not yet exist.

## Run the local Linux test

Build `ptx-convert-cli` from the pinned upstream checkout in its `scraft-bridge` workspace with `cargo build --locked -p ptx-convert-cli`. Then run this command from the Protools checkout with Python 3 available.

```sh
SOUNDCRAFT_PTX_CONVERTER=/absolute/path/to/ptxconv \
SOUNDCRAFT_TEST_PTX_KIT=/absolute/path/to/ptx-session-kit \
cargo test --locked -p soundcraft-engine --test ptx_interchange -- --ignored
```

The test generates an original PCM file and PTX authoring spec. It creates the PTX using the toolkit's Python authoring interface, exercises SoundCraft's Rust conversion path, and checks the exported PTX with the separate Python inspector. No external sessions, samples or presets are copied into the Protools tree. A successful Python inspection is not an open in the Pro Tools reference application.

## Prepare the reference-open package

Build the CLI from Codex-Dex with `cargo build --locked -p soundcraft-cli`. Use the same pinned converter and Python inspector as the Linux test.

```sh
python3 scripts/ptx-reference-pack.py \
  --cli "${CARGO_TARGET_DIR:-target}/debug/soundcraft-cli" \
  --converter /absolute/path/to/ptxconv \
  --kit /absolute/path/to/ptx-session-kit \
  --revision "$(git rev-parse HEAD)" \
  /absolute/path/to/new-dx201-reference.zip
```

The script starts with a blank SoundCraft session, synthesizes two PCM sources, applies edits and mixer settings through the engine, and exports using `file.export_ptx`. It checks the native track names, source offsets, clip positions and lengths, fader and pan, and linked WAV bytes both before packaging and from the extracted archive. The archive includes the exact expected values and checksums. The clean-room observer should keep the audio beside the extracted PTX and open that file in Pro Tools. Record the Pro Tools version, whether the file opens with both editable tracks and without a relink prompt, and any discrepancies. The package itself does not close DX-201.
