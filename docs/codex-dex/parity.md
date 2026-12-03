# Codex-Dex parity inventory

The baseline is the fork's `main` at `a67a0632809021f7745cd20ddfb0ef1389759717`. The initial reference is Pro Tools 2026.4, the edition of Avid's guide corresponding to the 2026.4.1 target in the fork's existing comparison. Page numbers below are printed page numbers. [Avid Pro Tools Reference Guide 2026.4][guide] · [Existing target assessment](../target-app-parity.md)

The requested inventory target is **1,000 distinct gaps**. Each numbered row describes a separate user outcome, identifies where the baseline falls short, and states a check for closing the gap. All rows below are open. A menu entry can cover a workflow partially, so menu counts alone cannot establish parity. Dependency and verification limits are recorded next to the relevant outcome.

Development uses original SoundCraft controls, artwork and fixtures. Public documentation establishes user behavior, and public specifications govern format and protocol implementations. Work that depends on licensed services, hardware or platform-specific functionality stays open until those prerequisites and acceptance checks are met. [Clean-room standard][clean-room]

## Interchange and delivery

| ID | User outcome | Baseline and reference | Acceptance |
|---|---|---|---|
| DX-001 | Export a selected edit as linked-media AAF | The AAF commands analyze and import. There is no export command. Guide pp. 686–691. [Commands][aaf-commands] | Export two selected tracks and their WAV dependencies, reopen the sequence in an independent conforming reader, and compare edit positions, source offsets, lengths and channel order. Unselected tracks are excluded. |
| DX-002 | Open AAF with embedded audio media | The importer builds sources from external WAV files in a supplied media directory. Guide pp. 23–24, 673–678. [Importer][aaf-import] | Import publicly specified embedded PCM from a generated fixture without supplying external WAV files. Verify audio samples, edits and rejection of invalid essence references. |
| DX-003 | Bring AAF sequences with mixed media rates into one session | Import checks matching media metadata and rejects an incoming session rate different from a populated destination. The supported subset excludes mixed-rate AAF media. Guide p. 677. [Importer][aaf-import] · [Format assessment][formats] | Import linked 44.1 and 48 kHz clips into a 48 kHz session. The clips retain temporal position, handle duration and pitch. |
| DX-004 | Import AAF transitions as editable audio crossfades | The strict import subset covers SourceClip and Filler edits. Transitions are unsupported. Guide pp. 678–681. [Format assessment][formats] | Import a valid overlap transition from a generated AAF and edit its boundary in the timeline. Verify duration, audible overlap and undo. |
| DX-005 | Import AAF clip gain | The strict AAF subset omits gain. Guide pp. 678–681. [Format assessment][formats] | Import a supported static gain operation and retain it as editable clip gain. The original media remains intact and applying the same gain twice is avoided. |
| DX-006 | Import legacy OMF audio edits | Session interchange exposes AAF import. OMF import is absent. Guide pp. 673–678. [Commands][aaf-commands] · [Format assessment][formats] | Read a generated OMF sequence with documented PCM media, map tracks and source offsets, and reject unsupported objects with a specific error. |
| DX-007 | Deliver edited tracks as OMF | The file export surface has no OMF writer. Guide pp. 686–692. [Format assessment][formats] | Export a supported edit range to OMF and open it in an independent conforming reader. Verify selected track order, offsets and manifests for linked media. |
| DX-008 | Bounce a mix directly to MP3 | Bounce supports PCM and FLAC output. MP3 is supported for input. Guide pp. 1614–1623. [Format assessment][formats] | Select MP3 from the same bounce workflow as WAV, decode the output with an independent reader, and verify channel count and duration within the codec's frame tolerance. |
| DX-009 | Import an ADM broadcast WAV as editable bed and object tracks | The current WAV interchange lacks ADM object and bed import. Guide pp. 1746–1748. [Gap G-12][gaps] | Import a generated ADM fixture under the applicable public specification. Resolve bed channels, object IDs and their position timeline, and preserve channel association after reopening. |
| DX-010 | Deliver an ADM master with audio and object metadata | The current WAV writers cannot export an ADM master. Guide pp. 1749–1754. [Gap G-12][gaps] | Export a short bed-and-object sequence and validate PCM channel mapping, object automation, timestamps and metadata references with an independent ADM validator. |

## Session and media workflow

| ID | User outcome | Baseline and reference | Acceptance |
|---|---|---|---|
| DX-011 | Create a session from a reusable template | The project documents templates as missing. The built-in demo and normal session-open workflow do not provide a template library. Guide pp. 222–224, 244–245. [Gap G-16][gaps] | Save a template with routing, groups and empty tracks, create two independent sessions from it, and verify session saves cannot overwrite the template or each other. |
| DX-012 | Create a new track from a saved track preset | The preset loader applies data to previously selected tracks. Guide pp. 403–405. [Preset commands][presets] | Choose a preset while creating a track, derive track kind and width, and restore its configuration in a single undoable operation. |
| DX-013 | Recall inserts alone from a track preset | The current preset load action applies the supported mixer, inserts, sends and instrument together. Guide p. 405. [Preset commands][presets] | Recall only the insert chain. Confirm fader, sends and instrument settings are unchanged, and undo restores the previous chain including its parameters. |
| DX-014 | Recall sends alone from a track preset | The current loader has no per-component recall controls. Guide p. 406. [Preset commands][presets] | Restore sends from a preset while retaining inserts and fader automation. Missing destination paths must produce an actionable result. |
| DX-015 | Find saved track presets by tag | The workspace menu opens the existing file navigator. Its entry filter accepts audio, MIDI, session files and folders. Guide pp. 406–408. [Workspace implementation][workspace] | Give two presets a shared tag and a third a different tag. A tag query finds the expected two across nested folders after an app restart. |
| DX-016 | Preview an audio file before importing it | The workspace panel opens a file on double-click. It provides no audition transport. Guide pp. 517–520. [Workspace implementation][workspace] | Start, stop and switch audition between two generated files without adding clips, moving the project playhead or changing project undo history. |
| DX-017 | Search a media workspace by filename | The workspace enumerates one folder, sorts and displays entries, with no search query. Guide pp. 492–509. [Workspace implementation][workspace] | Search a chosen library and find matching media across its subfolders. A canceled or superseded search does not replace the latest results. |
| DX-018 | Rename multiple selected tracks in one operation | Track editing supports individual names. The branch gap assessment identifies bulk renaming as missing. Guide pp. 330–331. [Gap G-16][gaps] | Preview a numbered series in track order, apply it to the selection, and undo the entire rename once. IDs, routing and clips remain attached to their original tracks. |
| DX-019 | Rename multiple existing audio clips by a shared rule | The current catalog provides individual clip naming and import naming. A bulk clip rename remains a gap. Guide pp. 442–444. [Gap G-16][gaps] | Apply a prefix or replacement across selected clip labels. Unselected clips and referenced files keep their names, and undo restores the labels in one step. |
| DX-020 | Rename multiple markers by a shared rule | The batch rename gap includes marker workflows. Guide p. 1186. [Gap G-16][gaps] | Preview and apply numbering across selected timeline markers. Their positions and any associated ranges remain intact, including after save and reopen. |

## Editing and processing

| ID | User outcome | Baseline and reference | Acceptance |
|---|---|---|---|
| DX-021 | Crossfade loop boundaries while creating an audio loop | Clip looping supports count, length and fill. The loop command exposes no crossfade parameter. Guide pp. 1222–1223. [Clip-loop tests][clip-more] · [Gap G-04][gaps] | Enable a fade and loop material with mismatched endpoints. Verify a continuous rendered splice at each eligible boundary, the requested total duration, and one-step undo. |
| DX-022 | Stretch percussion while retaining distinct onsets | The clip warp path selects the same stretch renderer for non-varispeed modes. The rhythmic selection does not choose a transient-aware algorithm. Guide pp. 1320–1323. [Warp implementation][clip] | Use a generated transient pattern with audio between hits. The mode moves onsets to intended positions and preserves transient clarity within defined fixture tolerances. |
| DX-023 | Stretch monophonic material with a source-appropriate method | The monophonic setting selects the shared non-varispeed renderer. Guide pp. 1320–1323. [Warp implementation][clip] | Stretch a synthesized melody with changing pitch. Retain its note sequence, duration and pitch according to fixture tests that exercise the monophonic method. |
| DX-024 | Correct a clip's pitch without changing its length or replacing its original audio | The offline processor can render a pitch shift. Elastic clip properties currently use a time ratio and original-source bookkeeping for warp. Guide pp. 1337–1339. [Warp implementation][clip] · [Gap G-15][gaps] | Adjust one clip's pitch, maintain the edit boundary, and restore the unshifted clip with the source reference intact. Confirm the setting survives session reopen. |
| DX-025 | Transcribe a selected audio clip | The transcription settings command stores enable and language values. It does not produce text from audio. Guide pp. 1275–1277. [Setup commands][setup] | Transcribe original test speech with a permitted model, attach words and clip-relative positions, and keep unrelated audio and session edits unchanged. |
| DX-026 | Search a transcript and place the edit cursor at a result | The project has settings and a view flag, with no timed transcript search. Depends on DX-025 or track transcription. Guide pp. 1279–1289. [Setup commands][setup] · [Gap G-18][gaps] | Load an original timed transcript with repeated words, select the second match, and verify the cursor moves to that occurrence's current timeline position. |
| DX-027 | Use an external sidechain to control a dynamics insert | The plugin ecosystem assessment documents the missing key-input routing. Guide pp. 1505–1506. [Gap G-13][gaps] | Feed a tone to the main input and gated pulses to a separate key input. The insert ducks during key pulses while the sidechain signal itself is absent from the output. |
| DX-028 | Compensate latency on the sidechain route | The existing mix does not provide external sidechain routing or compensation. Depends on DX-027. Guide pp. 1478–1479, 1506. [Gap G-13][gaps] | Add a known-delay processor ahead of the key input and verify the gain-reduction timing stays aligned to the corresponding main-input event. |

## Audio I/O and MIDI

| ID | User outcome | Baseline and reference | Acceptance |
|---|---|---|---|
| DX-029 | Map a named recording input path to explicit hardware channels | Take planning parses a first channel from the hardware route name and selects consecutive channels. Guide p. 59. [Take planning][audio-io] | Map two distinguishable device channels in the chosen order, reopen the session and confirm a stereo recording retains that order. |
| DX-030 | Reuse an I/O configuration in another session | I/O setup manages individual paths and buses. It exposes no configuration-file import or export. Guide pp. 95–96. [Setup commands][setup] | Save a profile with two paths in a documented SoundCraft format, import it into another session, and preserve that session's tracks and unrelated configuration. |
| DX-031 | Temporarily deactivate a shared I/O path while retaining track assignments | Path management supports renaming and deletion. It has no nondestructive activation state. Guide pp. 86–87. [Setup commands][setup] | Deactivate an output path used by two tracks. Verify the path goes silent and both assignments work again when the path is reactivated. |
| DX-032 | Suppress duplicate software monitoring during hardware-direct monitoring | Low-latency monitoring sets an option flag. The desktop monitor path does not consult it. Guide p. 771. [Setup commands][setup] · [Desktop audio][desktop-audio] | On a supported device or a representative test backend, enable direct monitoring and confirm recording continues while the duplicate software monitor signal is suppressed. |
| DX-033 | Compensate the timeline position of a recording for interface delay | The audio recording plan places takes at its start position without interface latency data. The guide describes conversion-delay compensation for supported hardware on p. 69. [Take placement][record] | Route a generated impulse through a known delayed input. Its recorded position aligns with the source when compensation is enabled and retains the expected offset when disabled. |
| DX-034 | Play a MIDI clip through an external device on a chosen channel | Device connections handle input. MIDI clip playback sends events to an instrument plugin. Guide pp. 800–801. [Device MIDI][device-midi] · [MIDI playback][mix-midi] | A Linux virtual MIDI receiver gets note and release messages on the selected channel. Another receiver sees no events from the track. |
| DX-035 | Send tempo-following MIDI Beat Clock to a chosen destination | Beat Clock setup persists a destination and offset but sends no clock. Guide pp. 743–744. [Setup commands][setup] | A selected virtual sink receives tempo-correlated clock ticks across a tempo change. Unselected ports receive no clock. |
| DX-036 | Disable MIDI Thru while continuing to capture input | The MIDI Thru command stores a flag. The live input path uses track arm and monitor state. Guide p. 796. [Setup commands][setup] · [Live MIDI][live-midi] | Disable MIDI Thru while armed. Recording captures an injected note, while live monitoring stays silent and existing clip playback continues. |
| DX-037 | Start a MIDI take on the first incoming note | The preference surface includes a label, while starting the transport begins the take immediately. Guide p. 798. [Preferences][preferences] · [Desktop transport][desktop-transport] | Arm the mode, leave inputs idle and inject a note. Nothing records during the idle interval and the first note starts at the armed record position. |
| DX-038 | Add MIDI to existing material in Merge mode | The mode toggle exists. Recording always uses clip placement that replaces material under a take. Guide p. 799. [Options][options] · [MIDI take placement][midi-take] | Overdub a new note into a range containing an existing note. Merge retains both; Replace retains only the overdub within the recorded range. |
| DX-039 | Keep separate MIDI takes from successive recording loop passes | MIDI take construction builds one sequence per track over the loop rounds. Guide pp. 811–812. [MIDI take placement][midi-take] | Capture different notes on two passes. Select either take afterward and verify it plays only its own notes at their correct loop-relative timing. |
| DX-040 | Apply one MIDI playback timing offset across the session | Preferences include a global-offset label. The MIDI scheduler resolves per-track offsets. Guide p. 1045. [Preferences][preferences] · [MIDI playback][mix-midi] | Shift two MIDI instrument tracks by the same session offset. Their individual offsets remain effective and audio timing and clip positions stay fixed. |

## Verification and builds

1. Check each candidate against current code and tests before implementation. Update its baseline evidence when a command or workflow already provides some of the behavior.
2. Develop and integrate on Linux. For each closed item, record the commit and the executed acceptance check. Run the branch's repository checks and a Linux desktop playtest on the integrated commit.
3. After the Linux gate passes, build that integrated commit for `x86_64-apple-darwin`, `aarch64-apple-darwin` and `i686-pc-windows-msvc`. Record runner results, artifact architecture and checksums before linking downloads in the README.

[guide]: https://resources.avid.com/SupportFiles/PT/Pro_Tools_Reference_Guide_2026.4.pdf
[clean-room]: https://github.com/storytold/craft-contrib/blob/main/standards/clean-room.md
[gaps]: ../gaps.md
[formats]: ../file-format-parity.md
[aaf-commands]: ../../crates/engine/src/cmd/aaf.rs
[aaf-import]: ../../crates/engine/src/aaf.rs
[presets]: ../../crates/engine/src/cmd/track_more.rs
[workspace]: ../../crates/ui-egui/src/panels/windows.rs
[clip-more]: ../../crates/engine/src/cmd/clip_more.rs
[clip]: ../../crates/engine/src/cmd/clip.rs
[setup]: ../../crates/engine/src/cmd/setup_more.rs
[audio-io]: ../../crates/engine/src/io.rs
[desktop-audio]: ../../crates/ui-egui/src/app/audio.rs
[record]: ../../crates/engine/src/io/record.rs
[device-midi]: ../../crates/playback/src/midi.rs
[mix-midi]: ../../crates/mix/src/midi.rs
[live-midi]: ../../crates/mix/src/live_midi.rs
[preferences]: ../../crates/ui-egui/src/preferences.rs
[desktop-transport]: ../../crates/ui-egui/src/app/playback.rs
[options]: ../../crates/engine/src/cmd/options.rs
[midi-take]: ../../crates/engine/src/io/midi_take.rs
