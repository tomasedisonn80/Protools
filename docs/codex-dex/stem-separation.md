# Stem separation on Codex-Dex

Open **Window → Stem Separator**. Select a nonempty range on one active mono or stereo audio track and choose **Separate Timeline Selection**, or choose **Separate Audio File** for a standalone file. File analysis works without creating, saving, or editing a session. Timeline analysis uses the isolated pre-fader signal and leaves the original clips and edit selection intact. Analysis runs in the background on desktop and can be canceled.

The three results are **Tonal** (sustained harmonic material), **Transient** (short broadband events), and **Residual** (the remaining signal). The original, MIT-or-Apache-2.0 model uses time-frequency masking with sustained and broadband signal priors. It does not identify singers or specific instruments, and sounds with similar spectral structure can bleed into the same output. It runs locally and does not download model weights or send audio anywhere.

Select any combination of results and choose **Audition Stems**. The results use one shared clock and follow the same relative position when you seek. **Stop Stem Audition** frees the preview without stopping project transport. A single audition segment uses the application's bounded preview buffer. Seek to a later position to audition from there.

**Place Stems on New Tracks** puts each selected result on its own track, aligned to the original timeline selection start or to the current insertion point for a standalone file. To use existing tracks, drag **Drag Selected Stems to Timeline** onto the first destination. The remaining results go to the next visible compatible audio tracks in track order, skipping incompatible, hidden, or frozen tracks. All dropped clips start at the same snapped position. If there are not enough compatible tracks, the drop does nothing. Both placement routes are single undoable edits. **Clear Stem Results** frees the temporary results without deleting placed audio. Once saved, placed audio reopens as ordinary session media.

Timeline inputs are bounded to eight million channel samples total. Standalone inputs must be complete mono or stereo files within the decoder's 30-second and frame limits. Files can be trimmed externally or imported and separated as timeline excerpts.

For non-UI use, `stem.separate` accepts either `{"path":"mix.wav"}` or `{"track":27,"start":1200,"end":13200}` in session samples. `stem.results` returns the result generation, rate, alignment, dimensions, and labels. `stem.place` takes optional `generation`, `stems` (0, 1, or 2), `at`, and `tracks`. Call `stem.clear` to discard temporary results.

## Local Linux regression fixtures

The DSP fixture synthesizes a known tone, spaced broadband impulses, and low deterministic noise. It checks tonal correlation, transient rejection of the tone, impulse amplitude and timing, and per-sample reconstruction. The engine fixtures check nonzero selection offsets, one-step undo, and reopened media. The desktop fixtures drive the audition and drag UI and check actual callback or timeline audio rather than relying on labels.
