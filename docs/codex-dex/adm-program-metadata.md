# Choose program metadata for ADM delivery

Open **File → Export → Selected Tracks as ADM Master…** or **ADM Master and Re-renders…**. Pick the source under **Program metadata source**.

- **Standard program defaults** stores the ITU stereo option with zero trims.
- **Current renderer settings** stores the current session's Renderer setting (ITU stereo, front pair, or binaural) and its output, center, surround, and height trims.
- **Previous ADM master** copies that same program record from a compatible saved master. A master without the record, or with an unsupported record, cannot be selected as the source.

The selection does not copy beds, objects, motion, object headphone settings, track names, or audio from the previous master. The current session still supplies those. It also does not change any speaker re-render or copy personal headphone calibration. **Inspect ADM Master** shows the stored program mode and trims when available.

The BW64 file carries a private `scpm` chunk containing UTF-8 JSON with schema `org.soundcraft.adm.program`, version `1`, and a `renderer` record. Its `downmix` is `itu`, `front_pair` or `binaural`. The four `trim_db` values are ordered output, center, surround, and height, each between −24 and +12 dB. This record does not extend the BS.2076 ADM XML or claim support for a proprietary renderer's metadata. Readers without support for the private chunk can still use the standard scene and PCM.

The `file.export_adm` and `file.export_adm_bundle` commands take `program_metadata` with `{"source":"defaults"}`, `{"source":"current_renderer"}`, or `{"source":"previous_master","path":"previous.wav"}`. Omitting the argument keeps the original export behavior without the private chunk.
