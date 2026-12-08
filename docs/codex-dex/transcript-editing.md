# Editing with a timed transcript

Open **Window › Transcript**, select one audio clip, and choose **Import Timed
Text**. Paste tab-separated rows with start and end in milliseconds relative to
that clip, then the word or short text. To mark speakers, add a fourth column
with a consistent label such as `A` or `B`. Leave it blank when the speaker is
unknown. Three-column transcripts remain valid.

Select an edit range and the tracks to operate on. In the Transcript window,
choose **Split at Sentence Boundaries** or **Split at Speaker Changes**. Sentence
splits use the onset of the word after sentence-end punctuation. Speaker splits
use the onset of the first word with a different known label. An unknown speaker
does not trigger a split. Only boundaries strictly inside the selection and an
eligible clip are used. Overlapping clips without a matching transcript and
locked clips are left alone. One Undo reverses the entire split operation.

The `transcript.separate` command accepts `mode` (`sentence` or `speaker`),
optional `tracks`, and optional `start` and `end`. It uses the current edit
selection when no range is supplied. This edits an existing transcript. It does
not automatically recognize speech or identify speakers.
