# Attribution

Every asset bundled with or committed to SoundCraft is listed here with its author, source and
license. `cargo xtask assets` fails CI when a tracked asset file has no row.

**Rule:** no Avid, Pro Tools, Adobe or other proprietary icons, images, sounds or presets — ever.
Assets must be original, public domain (CC0) or permissively licensed. See `AGENTS.md`.

## Icons

All UI icons (tools, transport, track buttons) are drawn procedurally in
`crates/ui-egui/src/icons.rs` by the SoundCraft contributors (MIT OR Apache-2.0). No UI icon image
files are used. The app icon (`assets/app-icon/`, a singing nightingale drawn as original SVG by
the SoundCraft contributors) is listed under Files below.

## Audio

The demo session's audio (drums, bass, pad) and its MIDI parts are synthesised in code in
`crates/engine/src/demo.rs` by the SoundCraft contributors (MIT OR Apache-2.0). No sample files
are bundled.

The DX-201 reference-open package generates two original mono sine tones in
`scripts/ptx-reference-pack.py` (SoundCraft contributors, MIT OR Apache-2.0). The script exports
the session and audio to a disposable verification archive. No vendor samples or templates are used.

The Workspace acceptance tests generate a short mono AAF sequence with SoundCraft's exporter
and a directory of short WAV files with `craft-audio` from constant sample values. The generators
are in `crates/ui-egui/tests/it/workspace_search.rs` by the SoundCraft contributors (MIT OR Apache-2.0).
The same module synthesizes a sine tone, transients and a repeating click loop in Rust for the
Workspace waveform and source tempo tests. The generated files are written only to test folders.
For cue audition, the same module generates two pulses with opposite polarity to verify which
part of the source reached the output.
Split-stereo preview fixtures encode original constant PCM channels with different levels and sample rates.
Preview gain tests use original stereo PCM cues and a separate generated project signal.
The loop preview fixture generates a one-second stereo cue with two distinguishable sections.
Automatic preview cases use generated PCM cues, including temporarily missing catalog and search files.
The shortcut fixture generates distinct PCM signals for the project and for a Workspace cue.
The file ratings fixture generates two original PCM recordings in an external library.
The library registration fixture generates three original PCM recordings in separate folders.
Filename search cases generate small constant-amplitude WAV files with different names and
locations using the same Rust test module and license.
The metadata index test uses the same original PCM generation to verify refreshes and
uses an intentionally truncated fixture for a file whose header cannot be read.
Workspace file operation tests also generate their disposable WAV fixtures from constant samples.
Metadata search fixtures use the same generated samples and encode original author and description
values in Broadcast Wave headers.
The Workspace column-view fixture in `crates/ui-egui/src/panels/windows/workspace/column_views.rs` generates original PCM at two sample rates (SoundCraft contributors, MIT OR Apache-2.0). Its directory pagination fixture generates original constant-sample PCM.
The Workspace tempo audition fixture in `crates/ui-egui/src/panels/windows/workspace/preview.rs` generates original tone bursts, a constant project mix, and declared WAV loop timing (SoundCraft contributors, MIT OR Apache-2.0).
The Workspace production channel search fixture in `crates/ui-egui/src/panels/windows/workspace/production.rs` generates original Broadcast Wave PCM, scene and take tags, and recorded-channel labels (SoundCraft contributors, MIT OR Apache-2.0).
The shared-project revision note fixture in `crates/ui-egui/tests/it/shared_project_versions.rs` generates an original PCM dialogue signal (SoundCraft contributors, MIT OR Apache-2.0).
The shared-project cache preference fixture in `crates/ui-egui/tests/it/shared_project_cache.rs` generates an original short PCM dialogue signal (SoundCraft contributors, MIT OR Apache-2.0).
The multi-key sorting fixture varies source sample rate and length, with one truncated header.
The two-catalog comment fixture generates one Broadcast Wave recording and changes its description between reads.
The catalog tagging, bulk comment, and portable collection fixtures generate original PCM takes from constant samples.
The Workspace transfer-only audio and session fixtures in `crates/ui-egui/src/panels/windows/workspace/transfer_folders.rs` generates two original PCM takes (SoundCraft contributors, MIT OR Apache-2.0).
The saved search catalog fixture in `crates/ui-egui/src/panels/windows/workspace/catalog.rs` generates original PCM takes in two directory levels (SoundCraft contributors, MIT OR Apache-2.0).
The embedded comment editor fixture generates Broadcast Wave PCM, originator data, and an unrelated private RIFF chunk.
The catalog reference, virtual folder, relink, offline placement, and asset favorite fixtures use generated WAV files in disposable library folders.

The Task Manager acceptance fixture in `crates/ui-egui/src/media_tasks.rs` generates original
PCM room tone, distinct copy-batch takes, a playback-deferral cue, and a generated library for the index-priority case from constant samples (SoundCraft contributors, MIT OR Apache-2.0).

`crates/ui-egui/tests/it/missing_audio.rs` generates PCM takes from constant samples with
`craft-audio` to test missing-media discovery, verification and playback. These test files are
original work by the SoundCraft contributors (MIT OR Apache-2.0) and are not bundled.

The integrated ARA editor tests synthesize original stereo PCM in
`crates/clap-host/tests/ara_bridge.rs` and `crates/ui-egui/tests/ara_editor.rs`, by SoundCraft
contributors (MIT OR Apache-2.0). The tests build the original native test plug-in and X11
keyboard helper from `crates/clap-host/tests/ara_fixture/`, under the same licence. The generated
media and binaries are not bundled. The published test-only header versions and their licences
are listed in [the ARA verification guide](docs/codex-dex/ara-editor.md).

The RustCrypto `sha2` 0.10.9 dependency fingerprints native media before a managed copy.
It is maintained by RustCrypto and licensed MIT OR Apache-2.0.
https://github.com/RustCrypto/hashes/tree/sha2-v0.10.9/sha2

The picture processing tests in `crates/ui-egui/src/video_track.rs` and
`crates/ui-egui/src/video_track/gpu.rs` generate original H.264 movies and synthetic image planes
in code, by SoundCraft contributors (MIT OR Apache-2.0). The H.264 files are written only to
disposable test folders and are not bundled.

The sliced WAVE loop fixtures are generated by the SoundCraft contributors (MIT OR Apache-2.0)
in `crates/engine/tests/support/sliced_wave_fixture.rs` from original sample values and labelled
RIFF cue points. The engine and desktop tests create disposable WAVE files and do not embed or
redistribute native REX media.

The ADM language-programme tests synthesize a four-tone scene in
`crates/engine/tests/support/adm_programme_fixture.rs`, by SoundCraft contributors
(MIT OR Apache-2.0). The generated BW64 master and reference re-renders are not bundled.
The independent, test-only EBU ADM Renderer 2.1.0 (BSD-3-Clause-Clear) is not redistributed.

## Fonts

SoundCraft ships one font file, for the web build only. Everything else is the default fonts
shipped inside the `egui` crate (Ubuntu-Light: Ubuntu Font Licence 1.0; Hack: MIT; Noto Emoji:
OFL-1.1; emoji-icon-font: MIT) and, at runtime, the operating system's own UI fonts when available
(never redistributed).

The browser cannot reach the operating system's fonts, and egui's bundled faces carry no Han
glyphs, so a Simplified Chinese interface would draw boxes. `assets/fonts/NotoSansSC-SoundCraftSubset.ttf`
is therefore compiled into the web build alone (`crates/ui-egui/src/fonts.rs`): a subset of the
Noto Sans SC variable font, pinned at weight 400 and reduced with fontTools to the UI glyph set
(the zh-Hans catalog, GB 2312 level-1 common characters, ASCII, Latin-1 letters and the UI's
punctuation, arrows and triangles; about 1.1 MiB). It is SIL Open Font License 1.1 — see
`assets/fonts/OFL.txt`. Native builds never embed it and keep drawing with system fonts.

## Bundled egui font icons

These dependency fonts are embedded by the pinned egui font definitions; no font file is added
here. The subset uses default_fonts; the parent face uses monochrome_emoji_fonts.

| Asset | Author | Source | Licence |
|---|---|---|---|
| `epaint_default_fonts/fonts/egui-icons.ttf` | John Slegers (emoji-icon-font) | https://github.com/storytold/egui/blob/6d518fc799681571963842f95b55a6b68431b15a/crates/epaint_default_fonts/fonts/egui-icons.txt; original https://github.com/jslegers/emoji-icon-font | MIT (complete copyright and permission text in NOTICE) |
| `epaint_default_fonts/fonts/emoji-icon-font.ttf` | John Slegers | https://github.com/storytold/egui/blob/6d518fc799681571963842f95b55a6b68431b15a/crates/epaint_default_fonts/fonts/emoji-icon-font-mit-license.txt; original https://github.com/jslegers/emoji-icon-font | MIT (complete copyright and permission text in NOTICE) |

## Files

| Path | Author | Source | License |
|---|---|---|---|
| `docs/brand/artcraft-logo.svg` | ArtCraft Team | ArtCraft brand assets | ArtCraft brand terms (`docs/brand/LICENSE-brand.txt`) |
| `docs/brand/artcraft-logo.png` | ArtCraft Team | ArtCraft brand assets | ArtCraft brand terms |
| `docs/brand/artcraft-logo-white.svg` | ArtCraft Team | ArtCraft brand assets | ArtCraft brand terms |
| `docs/brand/artcraft-logo-white.png` | ArtCraft Team | ArtCraft brand assets | ArtCraft brand terms |
| `docs/brand/artcraft-mark.svg` | ArtCraft Team | ArtCraft brand assets | ArtCraft brand terms |
| `docs/brand/artcraft-mark.png` | ArtCraft Team | ArtCraft brand assets | ArtCraft brand terms |
| `docs/brand/artcraft-mark-black.svg` | ArtCraft Team | ArtCraft brand assets | ArtCraft brand terms |
| `docs/brand/artcraft-mark-black.png` | ArtCraft Team | ArtCraft brand assets | ArtCraft brand terms |
| `assets/fonts/NotoSansSC-SoundCraftSubset.ttf` | Google LLC / Noto Project Authors | Noto Sans SC variable font, subset to the UI glyph set and pinned at weight 400 (generated with fontTools by `docs/i18n/tools/subset_web_font.py`) | SIL Open Font License 1.1 (`assets/fonts/OFL.txt`) |
| `assets/fonts/OFL.txt` | Noto Project Authors / SIL | SIL Open Font License 1.1 text | OFL-1.1 |
| `assets/app-icon/icon.svg` | SoundCraft contributors | original (hand-placed SVG paths; placeholder app icon) | MIT OR Apache-2.0 |
| `packaging/macos/dmg/` (all files) | @XusBadia | original (macOS DMG window background and layout, from the app icon; see `packaging/macos/dmg/README.md`) | MIT OR Apache-2.0 |
| `assets/app-icon/soundcraft-1024.png` | SoundCraft contributors | original, rendered from `icon.svg` | MIT OR Apache-2.0 |
| `assets/app-icon/soundcraft-macos-512.png` | SoundCraft contributors | original, rendered from `icon.svg` | MIT OR Apache-2.0 |
| `assets/app-icon/soundcraft.icns` | SoundCraft contributors | original, rendered from `icon.svg` | MIT OR Apache-2.0 |
| `assets/app-icon/soundcraft.ico` | SoundCraft contributors | original, rendered from `icon.svg` | MIT OR Apache-2.0 |
| `assets/app-icon/hicolor/` | SoundCraft contributors | original, rendered from `icon.svg` (16–512 px PNGs and the scalable SVG) | MIT OR Apache-2.0 |
| `assets/app-icon/soundcraft-nightly.png` | SoundCraft contributors | original, rendered from `icon.svg` with the Nightly badge | MIT OR Apache-2.0 |
| `assets/app-icon/soundcraft-nightly-macos-512.png` | SoundCraft contributors | original, rendered from `icon.svg` with the Nightly badge | MIT OR Apache-2.0 |
| `assets/app-icon/soundcraft-nightly.icns` | SoundCraft contributors | original, rendered from `icon.svg` with the Nightly badge | MIT OR Apache-2.0 |
| `assets/app-icon/soundcraft-nightly.ico` | SoundCraft contributors | original, rendered from `icon.svg` with the Nightly badge | MIT OR Apache-2.0 |
| `docs/images/` | SoundCraft contributors | screenshots of SoundCraft rendered from the synthesised demo session | MIT OR Apache-2.0 |
| `crates/engine/tests/it/session_waveform_cache.rs` | SoundCraft contributors | original waveform fixture synthesized from repeating sample levels | MIT OR Apache-2.0 |
| `crates/ui-egui/tests/it/waveform.rs` | SoundCraft contributors | original progressive waveform fixture synthesized from repeating samples and transients | MIT OR Apache-2.0 |

- `crates/ui-egui/tests/it/field_recorder_criteria.rs` — SoundCraft contributors, original generated overlapping BWF takes and production tags for guide matching, MIT/Apache-2.0.

- `crates/ui-egui/tests/it/field_recorder_alternate_takes.rs` — SoundCraft contributors, original BWF signals and a midnight time-reference fixture for alternate guide takes, MIT/Apache-2.0.
- `crates/ui-egui/tests/it/shared_project_recovery.rs` — SoundCraft contributors, original shared-session PCM and file fixtures for local cache removal and recovery, MIT/Apache-2.0.
- `crates/ui-egui/tests/it/workspace_recorded_channel_names.rs` — SoundCraft contributors, original two-channel BWF samples, recorder tags and private chunk for channel-name editing, MIT/Apache-2.0.
- `crates/ui-egui/tests/it/resume_audio_imports.rs` — SoundCraft contributors, original PCM fixtures for saving and resuming transfer-only audio imports, MIT/Apache-2.0.
