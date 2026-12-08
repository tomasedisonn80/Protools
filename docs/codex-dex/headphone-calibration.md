# Personal headphone calibration

Open the Renderer window, expand **Monitor Trim and Downmix**, and select
**Load Headphone Calibration…**. Select your own measurement-derived or otherwise
authorized JSON calibration. Choose **Binaural Headphones** as the stereo downmix
to hear it on a two-channel monitor fed by a surround layout. Clear the
calibration to return to the standard analytic headphone response.

The calibration is local to the workstation. It is stored in preferences, not
in a session, renderer preset, speaker render, or ADM export. It adjusts the
analytic binaural renderer's maximum interaural delay and applies correction
gain independently to each ear. It is not an importer for proprietary profile
files or measured full impulse-response sets.

Example with a shorter interaural delay and asymmetric headphone correction:

~~~json
{
  "version": 1,
  "interaural_delay_us": 500,
  "ear_trim_db": [-2.0, 1.0]
}
~~~

Version 1 accepts a maximum delay from 100 to 900 microseconds and a correction
from -12 to +12 dB for each ear, left first. The standard response uses 640
microseconds and 0 dB correction. The profile file must be no larger than 4 KiB.
Invalid files leave the previous profile active.

For local automation, use the UI command `ui.headphone_profile` with a
`path` to load, `{"clear":true}` to clear, or an empty object to report
the local setting. The UI also exposes the profile status and load/clear
buttons to keyboard navigation and the accessibility tree.
