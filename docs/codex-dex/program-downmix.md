# Import a program stereo downmix

Open **Window → Renderer** and expand **Program Stereo Downmix**. Choose **Import Program Downmix…** and select a version 1 JSON file. The configuration is stored in the session. Choose **Clear Program Downmix** to restore the standard stereo fold-down. Both changes are undoable.

The matrix applies to the stereo re-render of an ADM delivery bundle and to stereo delivery-group renders. It uses the rendered 5.1 feed, including the objects routed into that feed. It does not change monitoring, the ADM master or its metadata, or discrete multichannel renders.

```json
{
  "version": 1,
  "channels": {
    "L":   { "trim_db": -3, "left": 1,     "right": 0 },
    "R":   { "trim_db": -3, "left": 0,     "right": 1 },
    "C":   { "trim_db": -6, "left": 0.707, "right": 0.707 },
    "LFE": { "trim_db":  0, "left": 0,     "right": 0 },
    "Ls":  { "trim_db": -3, "left": 0.707, "right": 0 },
    "Rs":  { "trim_db": -3, "left": 0,     "right": 0.707 }
  }
}
```

All six speaker entries are required. Each trim is in decibels and must be between −60 and +12. The left and right values are linear coefficients between −1 and +1. The renderer applies the trim before multiplying by each coefficient and summing into the destination. Zero removes a route and a negative coefficient inverts its polarity. Allow headroom for the sum.
