# Importing sliced WAVE loops on Codex-Dex

If an authorized loop converter produces WAVE with RIFF cue points, import that interchange file using **File → Import → Sliced WAVE Loop…**. SoundCraft reads and sorts the cues, preserves their labels when available, and places separate editable clips linked to one managed audio source. It does not modify the input file.

Enable **Set source tempo** to conform the slice starts to the project tempo at the insertion point. Without an override, the importer uses declared ACID loop tempo when present and otherwise preserves the file's timing. The audio within each clip plays at its original pitch. A faster project cuts tails at the next slice start. A slower project spaces out the slices without stretching their attacks or filling the gaps.

Set the fade duration and curve under **Preferences → Editing → Fades → Default Sliced-Loop Fade**. The importer adds fades on the facing edges of adjacent slices without moving their starts or changing the audio. Zero milliseconds leaves those edges without authored fades. Other clip and playback preferences work independently.

The engine command `file.import_wave_slices` accepts:

```json
{"path":"loop.wav","source_bpm":90,"at":48000,"fade_ms":2,"fade_shape":"equal_power"}
```

Omitting `track` creates a matching mono or stereo track. An explicitly targeted track must have the same channel count and an empty destination span. In the desktop, omitted fades use your local preference. The standalone engine defaults to no fades.

This importer supports cue-marked WAVE and RF64, not native `.rex` or `.rx2`. It does not decode or run the Reason SDK. DX-333 and DX-711 still need a permitted REX reader and a native REX fixture.

## Linux verification

```sh
cargo test --locked -p soundcraft-engine --test sliced_loops
cargo test --locked -p soundcraft-ui-egui --test sliced_wave
```

The local fixtures generate [RIFF WAVE](https://www.mmsp.ece.mcgill.ca/Documents/AudioFormats/WAVE/WAVE.html) PCM with out-of-order cue points, labels, an optional tempo declaration, and discontinuities between slices. The engine checks their sample positions, rendered fade curves, unchanged timing with fades turned off, project reopen, undo, sample-rate conversion and rejection of invalid placements. The desktop test exercises the File menu dialog and uses saved fade preferences on the imported clips.
