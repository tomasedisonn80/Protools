# CLAP sample input

A CLAP instrument can opt in to accepting edited timeline audio by returning this extension table from its plug-in `get_extension` for `org.soundcraft.sample-input/1`.

```c
typedef struct {
    bool (CLAP_ABI *set_sample)(const clap_plugin_t *plugin,
                               uint32_t sample_rate,
                               uint32_t channel_count,
                               uint64_t frame_count,
                               const float *const *channels);
} soundcraft_clap_sample_input_v1;
```

The host calls `set_sample` on its control thread after initialization, while the instrument is inactive. Every channel points to exactly `frame_count` readable planar 32-bit floating-point samples at `sample_rate` Hz. Channel order and sample polarity match the edited clip source. The plug-in copies what it needs before returning and must not keep the pointers. Return `true` after accepting the audio or `false` to reject it. With zero counts and a null channel table, clear the current sample.

The host may call a fresh inactive instance to check that it accepts the audio. After a successful delivery, the sample stays available to that instance across activation and deactivation until replaced or cleared. SoundCraft saves the edited audio as project media and sends it to newly created instrument instances, including after reopening or Undo. The extension supplies audio only and leaves sample mapping and instrument controls to the plug-in.
