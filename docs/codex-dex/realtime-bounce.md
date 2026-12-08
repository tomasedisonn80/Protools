# Bounce a mix in real time

In the desktop **File → Bounce Mix** dialog, select **Real-time bounce**. SoundCraft takes a snapshot of the session, including current plug-in settings, and processes it at the session's playback rate. Hosted plug-ins run in playback mode instead of offline mode. The output keeps the selection's sample length, including any requested picture-frame padding. Separate mixes render in sequence.

This is a single-pass bounce. Two-pass peak normalization and packing multiple stems into one file are available in offline mode. Normal lossless or lossy delivery options still apply. A bounce can be canceled from the progress window before publication and leaves any earlier output file alone.

The clocked graph does not capture a sound-card loopback or record external hardware. The Linux test uses an actual CLAP fixture whose effect is applied only in playback mode. The headless command is `file.bounce_mix` with `realtime: true`.
