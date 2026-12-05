# SoundCraft scene sketch format (`.scsketch`)

A scene sketch is an independent JSON document for launching clip cells without adding clips to
the edit timeline. The Sketch window (Window › Sketch) creates, saves, opens, plays and places
cells from this file. The extension is `.scsketch`; the current `schema` is `1`.

```json
{
  "schema": 1,
  "name": "Ideas",
  "sample_rate": 48000,
  "tempo_bpm": 120.0,
  "beats_per_bar": 4,
  "quantum_beats": 4,
  "scene_bars": 4,
  "tracks": ["Drums", "Bass", "Keys"],
  "scenes": [
    { "name": "Scene 1", "cells": [null, null, null] },
    { "name": "Scene 2", "cells": [null, null, null] }
  ],
  "sequence": [0, 1, 0],
  "repeats": 2
}
```

- `tracks` names the sketch columns. Every scene has exactly one `cells` entry per track, in the
  same order. `null` is an empty cell.
- A populated cell is `{"name": "...", "samples": [..]}`: mono 32-bit float samples at
  `sample_rate`, owned by the sketch file. Empty cells and cells on other tracks are not played.
  The Sketch window fills a cell from an audio file (averaging channels to mono) or from a
  generated input recording pass. A recording pass starts in an empty cell, captures generated
  input against its own capture clock, commits only when stopped, and never writes to the edit
  timeline.
- `quantum_beats` is the launch quantization. A cell or scene triggered while stopped or playing
  starts at the next whole quantum boundary (a trigger exactly on a boundary starts there).
- `scene_bars` is the duration of one scene in a sequence. Scenes are placed at
  `scene_bars × beats_per_bar` intervals, in `sequence` order, for `repeats` complete passes.
  Repeating a scene means listing its index again; `repeats` repeats the whole sequence.
- Launching a cell, scene or sequence builds a temporary playback session for the audio host. It
  does not change the edit session, its clips or its Undo history.
- Placing a cell (Sketch window › Place … at Cursor) copies its samples into the edit session as a
  normal new audio source and clip at the current edit insertion. The sketch and its cell remain
  unchanged and can be launched again.

The format is intentionally local and portable: media is embedded in the JSON and no paths or
platform services are required. Files larger than 64 MiB are rejected on open, and saving a sketch
whose serialized form would exceed that limit fails before writing an unreadable file.
