# Preamp gains when opening sessions

In **Setup › I/O**, under **Inputs**, enable **Keep Preamp Gains When Opening
Sessions** to carry the currently known gain forward when another session binds
the same device and channel. Input path names can differ across projects. The
new session keeps its own bindings and digital trims, and the Inputs list
reports the current device gain. Channels with no known live gain use the new
session's saved setting.

This preference is local and off by default. Opening a session does not
rewrite it on disk. The live gains become the working session's starting gains
and are written to the project only if you save. To recall the saved gains
instead, turn the preference off and reopen the project.

The local verification uses SoundCraft's supported Mock Preamp backend, not a
physical preamp or a vendor protocol. The preference is available to UI
commands as `preserve_preamp_gains_on_open` in `ui.set`.
