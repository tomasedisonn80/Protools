# Grand-staff split in the Score editor

Select a MIDI or instrument part and open the Score editor with **Automatic
clef**. Open **Grand Staff Split** and set **First treble MIDI note**. For
example, 60 places written middle C in treble, while 61 places it in bass.
Written transposition is taken into account. Single-clef parts ignore the split.

The split is saved with the part, is undoable, and affects notation only. It
does not transpose any MIDI note, change playback, or change the existing
MusicXML and SVG export layouts. **Restore Default Staff Split** returns to the
original display. For automation, `file.score_staff_split` accepts a `track`
and `split` from 0 through 127, or `null` to restore the default.
