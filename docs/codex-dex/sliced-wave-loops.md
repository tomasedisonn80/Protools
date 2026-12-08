# Importing sliced WAVE and REX loops on Codex-Dex

If an authorized loop converter produces WAVE with RIFF cue points, import that interchange file using **File → Import → Sliced WAVE Loop…**. SoundCraft reads and sorts the cues, preserves their labels when available, and places separate editable clips linked to one managed audio source. It does not modify the input file.

Enable **Set source tempo** to conform the slice starts to the project tempo at the insertion point. Without an override, the importer uses declared ACID loop tempo when present and otherwise preserves the file's timing. The audio within each clip plays at its original pitch. A faster project cuts tails at the next slice start. A slower project spaces out the slices without stretching their attacks or filling the gaps.

Set the fade duration and curve under **Preferences → Editing → Fades → Default Sliced-Loop Fade**. The importer adds fades on the facing edges of adjacent slices without moving their starts or changing the audio. Zero milliseconds leaves those edges without authored fades. Other clip and playback preferences work independently.

The engine command `file.import_wave_slices` accepts:

```json
{"path":"loop.wav","source_bpm":90,"at":48000,"fade_ms":2,"fade_shape":"equal_power"}
```

Omitting `track` creates a matching mono or stereo track. An explicitly targeted track must have the same channel count and an empty destination span. In the desktop, omitted fades use your local preference. The standalone engine defaults to no fades.

## Native REX

For native `.rex` or `.rx2` files, use **File → Import → Sliced REX Loop…** or the `file.import_rex` engine command with the same options. Install the separate MIT-licensed [Chirashi 1.8.1](https://github.com/g-lok/chirashi/releases/tag/v1.8.1) converter and set `SOUNDCRAFT_REX_CONVERTER` to its absolute executable path before starting the app. Chirashi is not bundled and uses no Reason SDK. It reads the file's native slice table and tempo. SoundCraft checks the converted PCM file's cue points against that table before placing clips. The native tempo is used automatically unless you override it. The source REX file is never overwritten. When you save, the project saves decoded PCM with the slice edits and fade settings. File-scoped automation cannot run an external converter.

The supported subset uses contiguous, nonoverlapping mono or stereo slices that cover the whole source loop. If the converter reports gaps or overlaps, the import stops rather than changing the authored slice geometry. Linux evidence uses RX2.

## Linux verification

```sh
cargo test --locked -p soundcraft-engine --test sliced_loops
cargo test --locked -p soundcraft-ui-egui --test sliced_wave
```

The local fixtures generate [RIFF WAVE](https://www.mmsp.ece.mcgill.ca/Documents/AudioFormats/WAVE/WAVE.html) PCM with out-of-order cue points, labels, an optional tempo declaration, and discontinuities between slices. The engine checks their sample positions, rendered fade curves, unchanged timing with fades turned off, project reopen, undo, sample-rate conversion and rejection of invalid placements. The desktop test exercises the File menu dialog and uses saved fade preferences on the imported clips.

For native tests, export `SOUNDCRAFT_REX_CONVERTER` as described above and append `-- --include-ignored` to each test command. The Linux x86-64 release archive used in verification had SHA-256 `187ce0cc04d4a9964098f78559d7353fbbe1b12591a96a0750f63d4df85cf0c4`. The native fixture is authored locally from original synthesized PCM and three deliberately uneven slice boundaries by `crates/engine/tests/support/sliced_wave_fixture.rs`. It does not use any upstream samples or proprietary media. The test imports the encoded RX2, checks exact placement at a different project tempo, compares the rendered join samples with fades enabled and disabled, and verifies that save and reopen preserve the rendered fades.
