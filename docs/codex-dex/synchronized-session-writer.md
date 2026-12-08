# Protect a synchronized session while editing

On the desktop, choose **File → Open**, select the existing session, and enable **Protect synchronized session from another writer** before opening it. SoundCraft creates a small `.soundcraft-writer` sidecar next to the session and holds that claim until you close the session, open a different session, or quit normally. The owner can continue to save and revert.

If another client opens that session while the marker is present, it can listen and make independent edits, but it cannot save back to the original. Use **File → Save Session As…** to keep those edits in a new location. To edit the original, close or reopen after the first client releases the marker. In the command API, use `session.open` with `writer_protection: true` to request the claim. The response reports `writer_access` when protection or separate-copy mode applies.

This is cooperative protection for clients that see the same shared directory with atomic file creation, such as clients opening one shared filesystem. It does not provide a distributed lock for independently editable offline replicas or a synchronization service that propagates files only later. If an abrupt termination leaves a marker, confirm no client still holds the session before removing just that sidecar and reopening.
