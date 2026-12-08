# File-format parity

> **Last reviewed:** 2026-11-14 · **Last updated:** 2026-11-18 · **Change:** minor (retain SMF SysEx packets across import, sessions and export) · **Target:** Avid Pro Tools Ultimate 2026.4.1

Every format Pro Tools reads or writes, and ours. The Pro Tools list comes from the document types
its bundle declares (`CFBundleDocumentTypes` in Info.plist: names only, nothing else read) and its
documented import/bounce options. Ours comes from `craft-audio` in craft-libs (`DECODE_EXTENSIONS`,
`ENCODE_EXTENSIONS`, `detect_container`, `decode`), `crates/engine/src/cmd/file.rs`,
`crates/engine/src/score.rs`, `crates/engine/src/clip_group_file.rs` and `crates/video`.

**File formats: ~40 % ready** (estimated: weighted by how often a Pro Tools user hits each row;
session interchange carries a third of the weight and has only a strict AAF import subset). Remaining ≈ 70–120 h.

Legend: ✅ supported and tested · 🟡 partial · ❌ missing · — not applicable.

## Sessions and interchange

| Format | Pro Tools | Read | Write | Tests / notes |
|---|---|---|---|---|
| Pro Tools session `.ptx` (and `.ptf` from 7–9) | native | 🟡 | 🟡 | Modern PTX subset through a separately installed [PTX converter](codex-dex/ptx-interchange.md). Export still needs acceptance in the Pro Tools reference app. Legacy PTF is not supported by this integration. |
| Session templates `.ptxt` | read/write | ❌ | ❌ | We have no templates at all (G-16) |
| AAF (Advanced Authoring Format) | import/export | 🟡 | ❌ | #40. Strict subset: CompositionMob SourceClip/Filler edits with external mono/stereo PCM WAV; editable clips, handles, relink and timecode mapping. Standard linear audio dissolves import as editable overlapping clips. Custom transition curves, non-audio transitions and nested sequences are outside the supported transition subset. |
| OMF | import/export | ❌ | ❌ | Legacy, still delivered by some editors |
| Media Composer–compatible session | export | ❌ | ❌ | AAF variant |
| ADM BWF (Dolby Atmos master) | import/export | ❌ | ❌ | G-12 |
| SoundCraft session `.scraft` + `Audio Files/` | — | ✅ | ✅ | JSON (serde); mutated-file property test loads or fails cleanly; plugin state embedded. Fades save optional `curvature` (-1..1); missing values default to 0 and preserve legacy envelopes |
| Import Session Data (from another session) | Pro Tools sessions | 🟡 | — | From `.scraft` only |
| Session info as text | export | — | ✅ | `file.export_session_text` |
| Clip groups `.rgrp` / ours `.scgrp` | read/write | 🟡 | 🟡 | Our own `.scgrp` format; Pro Tools' clip-group files not read |
| Track presets, fade presets, I/O settings, workspace, sync settings | read/write | ❌ | ❌ | Their equivalents don't exist yet (G-16) |

A portable **Clip Group** can include picture clips and audio. Copy mode writes the
complete movie beside the group as a companion file. Reference mode stores paths
within the group folder. Import preserves the clip in-points, timing, and shared
group membership, including for reusable Clip List items.

AAF composition event slots can supply point and range markers independently of audio tracks. In the AAF import dialog, select **Import Timeline Markers** to bring marker names, comments, and positions into the destination ruler using the chosen timecode mapping. The supported marker slots use a zero event origin.

**AAF Effect Media** can select the original input or the rendered source before analysis
for an audio operation with a separate rendering. Each choice retains the operation's
edit position and duration. The original source choice requires one input SourceClip.
**Use supported clip effects** keeps the existing editable clip-gain workflow.

Select **Import Volume Automation** after analyzing a track with a supported AAF
linear amplitude envelope. The imported volume lane keeps the authored positions
and adds editable dB points where needed to follow the original gain curve.
The option starts off.

The AAF export dialog can align edits to picture frames. It rounds each exported boundary to the nearest frame at the session timecode rate, choosing the later frame at a tie. Adjacent edits share a boundary and retain their source in-points. Frame alignment requires enough audio after each in-point and leaves the source session's sample positions intact.

Native `.scgrp` files can be imported into the Clip List as reusable groups. Open the group's context menu to place it at the Edit cursor on new tracks or starting with a selected track. The saved group retains its relative timing, trims and fades, and every placement creates its own group of timeline clips.

The desktop Open Session dialog can open a safe-named copy in a new recovery folder. Recoverable audio files are copied into that project with portable names, and disambiguated names are listed alongside the original file paths. Recovery requires all referenced media to be readable.

**Save Session Copy In** can omit regenerable Elastic audio when keeping the
original audio format and sample rate. The copy keeps the original sources and saved Warp maps.
It rebuilds omitted audio when opened. Renders whose saved maps cannot reproduce
the same samples stay in the copy.

**Save Session Copy In** offers a destination sample rate independently of the
audio container and precision. The copy resamples managed audio and maps clip
boundaries, source offsets, automation and markers to the new sample grid while
keeping musical tempo and MIDI tick positions. The session that stays open keeps
its rate and media.

## Audio

**Bounce Mix** can write standalone AAC-LC as M4A. Choose the encoder default,
a constant bitrate in kbit/s, or a quality setting for variable bitrate.
Bounce presets preserve the chosen rate control.

For standalone MP3, choose an explicit constant bitrate or a quality preset.
Quality presets select a supported constant bitrate for the chosen sample rate.
The dialog shows the resulting bitrate and stores the choice in Bounce presets.

Choose **Pack stems into one Broadcast Wave** with at least two named Bounce Mix
sources to place each source's native channels in consecutive groups in the listed
order. The WAV speaker mask is zero because the combined channels describe
multiple stems. The BWF `bext` description starts with `SoundCraft stems v1 `,
followed by an ASCII JSON array listing each `name`, one-based `first` channel and
`channels` count. The `bext` timestamp identifies the delivery start. Pack supports
up to 32 channels and names whose map fits in the 256-byte description.

**Export Clips as Files** can write 16-bit or 24-bit integer WAV, AIFF and FLAC, or 32-bit float WAV and AIFF. The default is 24-bit WAV with dither off. Enable **Dither (TPDF)** for integer outputs when reducing precision.

| Format | Pro Tools | Read | Write | Tests / notes |
|---|---|---|---|---|
| WAV / BWF (PCM 16/24/32, float 32), `bext` | native | ✅ | ✅ | Native reader/writer, TPDF dither option; Float32 retains finite headroom (#791); also 8-bit and float 64 read. An empty data chunk followed by metadata reads as no audio; an unfinalised recording's audio is still read (#466). WAV bounces (mix and stems) carry a `bext` TimeReference: the session's timecode start plus the bounce start (#1296). |
| RF64 / BW64 (> 4 GiB) | read/write | ✅ | ✅ | Written above 4 GiB (`EncodeOptions::with_force_rf64` below it) |
| WAV `WAVE_FORMAT_EXTENSIBLE` multichannel with channel mask | read/write | ✅ | ✅ | `EncodeOptions::with_layout`; default 5.1 import creates a stereo track (#89, PR #128) |
| AIFF / AIFF-C | native | ✅ | ✅ (`fl32`) | Native; `fl32` retains finite headroom (#791) |
| FLAC | import | ✅ (symphonia) | ✅ | craft-audio's encoder |
| MP3 | import, bounce | ✅ (symphonia) | ❌ | G-21 |
| AAC / M4A / MP4 audio | import, bounce | ✅ | ✅ | Standalone AAC-LC bounce writes M4A. craft-audio's AAC-LC decoder; HE-AAC decodes its AAC-LC core only. MP4 and Matroska tracks import at their presentation length (edit list applied). G-21 |
| ALAC | import | ✅ | ❌ | |
| Ogg Vorbis | — | ✅ (symphonia) | ❌ | Beyond Pro Tools |
| Opus (Ogg, WebM, MP4), AC-3 / E-AC-3, MP1 / MP2 | — | ✅ | ❌ | craft-audio's decoders; E-AC-3 7.1 imports as its 5.1 downmix |
| CAF | — | ✅ (symphonia) | ❌ | |
| Sound Designer II (SD II) | import (legacy) | ✅ | — | File > Import > Audio reads signed, big-endian PCM from a `.sd2` or `.sdii` data fork with an adjacent RFC 1740 AppleDouble file named `._<filename>`. The resource fork supplies the sample size, sample rate and channel count. |
| ReCycle / REX | import | 🟡 | — | [Native sliced loops](codex-dex/sliced-wave-loops.md#native-rex) through a separately installed decoder, with Linux RX2 evidence |
| MXF audio (OP-Atom, OP1a) | import | ✅ | — | File > Import > Audio reads a single 16-, 24-, or 32-bit PCM sound track into managed session audio. The generated test fixture uses 48 kHz mono OP-Atom with a nonzero first sample. |
| iXML / polyphonic field-recorder metadata | read | ❌ | ❌ | G-17 |
| Peak overviews | `.wfm` cache | ✅ (own, in memory) | — | `craft_audio::peaks`; not cached on disk |

**Convert Imported WAV Files to Broadcast Wave** in Processing preferences writes managed copies of ordinary PCM WAV imports with a version 1 `bext` chunk at save. The copy uses the session's normal managed WAV precision and sample rate. For an input without a broadcast time reference, the converted file records zero.

Desktop Import Audio can convert managed media to the session bit depth. At the same
sample rate, widening integer PCM preserves its sample values. Reducing precision
to integer PCM applies TPDF dither once before placement. The saved managed audio
uses that selected depth and keeps the supported Broadcast Wave metadata fields.
The preserve-original choice continues to copy intact compatible files byte for byte.

**Interpret at session sample rate** keeps every decoded frame and plays it at
the session rate. This changes playback speed and pitch. A 48,048-frame production
take interpreted at 48 kHz lasts 1.001 seconds. Broadcast Wave time references
retain their absolute time when written at the session rate.

## MIDI and notation

**File › Export › Open Score in Notation App** writes the checked score parts
to a new MusicXML file in the chosen location and opens it in the application
selected in the dialog. SoundCraft keeps the MusicXML at that location. The app
choice is remembered until SoundCraft closes.

**Setup › MIDI › MIDI Studio** saves named MIDI input profiles with their port
names and channel assignments. Choose a profile in a MIDI or Instrument track's
input menu. Editing a profile updates the tracks that still use its binding.

**Setup › MIDI › Export MIDI Studio** writes a versioned JSON configuration with
each profile's alias, exact port name and channel (1–16, or null for all).
**Import MIDI Studio** restores the profiles in another session and updates
existing profiles with matching names. Profiles with other names remain
available. Files with duplicate names or unsupported versions are rejected
before changing the destination session.

**Setup › MIDI › Import MIDI Patch Names** reads a local MIDI Name Document
(`.midnam`). The supported documents describe one device model with named
patch banks, explicit MIDI Bank Select addresses and program numbers 0–127.
Patch lists can appear inside a bank or be referenced by name. Imported
definitions are stored in the session. Open **Track › MIDI Patch Names** on a MIDI
or Instrument track to select a device, bank and program by name.

**Track › MIDI Program Output** sends the default Bank Select MSB (CC 0),
Bank Select LSB (CC 32) and Program Change on each playback start. It accepts an
explicit hardware port and a channel from 1 to 16. Later Bank Select and Program
Change events in clips use that same port and channel. The dialog can start
with the address picked by name. Program output can be disabled independently
of the saved patch name.

**Setup › MIDI › External MIDI Monitor** forwards incoming MIDI channel
messages to a fixed output port and channel. Enable or disable it independently
of the project’s selected, monitored and armed tracks. The chosen port and
channel remain available when monitoring is disabled.

| Format | Pro Tools | Read | Write | Tests / notes |
|---|---|---|---|---|
| Standard MIDI File (type 0/1) | import/export | ✅ | 🟡 | Exported MIDI omits imported controllers and ignores the tracks filter (#87, #98; PR #125) |
| MusicXML (to Sibelius) | export | — | ✅ | `file.export_sibelius`, `score.rs` |
| Printable score | print | — | ✅ (SVG) | |

SMF `F0` and `F7` SysEx packets retain their payload, packet type and tick when imported,
saved/reopened in a session and exported to MIDI, including setup tracks containing only
SysEx. Split, trim, merge and consolidate preserve their clip-relative timing. Payload is
limited to 16 MiB across one MIDI file; an oversized import is refused before changing the
session. SysEx is retained for interchange, **not yet forwarded to instruments on playback**;
the import command reports that limitation when such packets are present. This does not
complete MIDI or XG playback parity.

**Edit > MIDI Clipboard** exchanges an edit selection or selected MIDI clips with the
desktop system clipboard as an RFC 2397 `data:audio/midi;base64,` URL containing a
Standard MIDI File. Select one MIDI or instrument track and an insertion point before
pasting. The destination tempo controls playback and the original notes retain their
durations, velocities and MIDI channels.

## Video

| Format | Pro Tools | Read | Write | Tests / notes |
|---|---|---|---|---|
| QuickTime / MP4, H.264 | import, bounce | ✅ | ❌ | Own pure-Rust decoder (Baseline/Main/High); mutated-movie fuzzing |
| ProRes (all flavours) | import | ✅ | ❌ | Own decoder |
| Motion JPEG | import | ✅ | ❌ | |
| HEVC, AV1 | import | ❌ | ❌ | G-17 |
| DNxHD / DNxHR, MXF video | import | ❌ | ❌ | G-17 |
| PCM MXF audio delivery | export | — | ✅ | File > Export > PCM MXF Audio renders the selected timeline range as clip-wrapped 48 kHz, 24-bit mono or stereo OP-Atom. The MXF timecode starts at the selection’s session timecode. |
| Bounce with video | export | — | ❌ | G-17 |

## Plugin and preset files

| Format | Pro Tools | Ours |
|---|---|---|
| AAX plug-ins | the only format it hosts | ❌ (cannot: Avid SDK licence, PACE signing) |
| VST3 / Audio Units / CLAP | — (AAX only) | ✅ hosted (ahead of Pro Tools) |
| Plug-in settings `.tfx` | read/write | ❌ (our own JSON presets per plugin) |

## Shared projects

**File › Save as Shared Project** publishes the current local session and its
media as a new SoundCraft project in an authorized shared directory and opens
its synchronized working copy. It includes current edits and leaves the local
original in place. Both the share and the local cache are selected explicitly.

**File › Export Standalone Copy** writes the current shared working copy and its
media into a new ordinary session folder. It works while the share is offline.
Each command requires an unused project name in the destination folder.

**File › Shared Projects** synchronizes a SoundCraft `.scraft` file from an
explicitly selected shared directory into a local cache folder. The shared
directory must contain all the project's linked media. Synchronizing creates a
complete cached snapshot and a separate local working copy. Regular Save
updates the local working copy.

**Open Offline** opens another working copy from the cached snapshot without
reading the shared directory, even if it is still connected. The app displays
the time of the last successful synchronization. A failed sync leaves the last
complete snapshot available.

**File › Shared Project Versions** saves names and complete media snapshots in
the authorized shared directory. Each version keeps a stable ID and creation
time. Restoring a version opens a new local working copy, preserving the
previous working copy and every named version. Version history requires access
to the shared directory.

**Import Tracks from a named version** copies checked tracks and their audio into
the open session as an undoable edit. The version and destination need the same
sample rate. Audio, MIDI, instrument, and other non-video editable tracks are
available. The master and video tracks stay with the named version. The next
Save writes imported media into the working session's own audio folder.

**Rename** in Shared Project Versions updates the selected version's display
name. Its version ID, creation time, note, session file and media stay intact.

Scheduled checkpoints for an open named version live in that shared project's
local cache under the version's stable ID. The backup count in Preferences
limits automatic checkpoints for each version. **File › Shared Project
Checkpoints** can apply that count immediately, save a manual milestone, or
restore a retained snapshot into a separate working copy. Manual milestones
retain their content and media independently of the automatic limit. The
shared directory can stay disconnected while you use cached checkpoints.
Use a checkpoint's **Remove** action and confirm to retire that local
snapshot. The version, its active working copy and other checkpoints remain
available.

## I/O profiles

**Setup › Export I/O Profile** writes a SoundCraft JSON profile tagged
`soundcraft-io-profile` with schema version 1. It records bus names, channel
layouts, output names, zero-based hardware starting channels and optional
path colors. **Import I/O Profile** adds compatible named paths to the current
session and preserves existing track routes, session settings and path order.
If a path name already has different assignments or a different width, the
app rejects the import before changing the session.

The **I/O Profile** field in New Session applies a chosen JSON file before
saving. Blank sessions take the profile's path order and hardware assignments.
Saved templates and the demo add compatible profile paths while retaining
their existing routing. Leave the field blank to use the session defaults.

In **I/O Setup**, **Capture Session Output Map** stores the current hardware
channel assignments in the session. Save the session to keep that map.
**Restore Session Output Map** applies saved channels to paths with the
same names and formats when the channels are available on the active
device. The comparison identifies missing paths, changed formats, and
unavailable hardware channels. Track routes and playback engine
preferences remain in place.

## Session launcher

Display preferences independently control the session launcher's startup and
after-close behavior. A startup file argument opens directly. From the
launcher, **New Session** opens the normal creation form and **Open Session**
chooses an existing session file.

## Revision history

| Date | Change | Summary |
|---|---|---|
| 2026-11-18 | minor | Retain SMF SysEx packets through MIDI import/export and session saves, including SysEx-only tracks; playback forwarding remains unsupported |
| 2026-11-14 | minor | Strict external-WAV AAF import with editable clips, relink and timecode mapping; export and the wider AAF/OMF feature set remain unsupported; readiness estimate unchanged |
| 2026-11-11 | minor | Audio formats come from `craft-audio` (craft-libs); `crates/audio-io` is gone. New on import: Opus, AC-3/E-AC-3, `.mov`/`.mka` audio; AAC, ALAC and MP2 no longer go through symphonia; `.aifc` is a writable name |
| 2026-11-02 | trivial | WAV bounces (mix and stems) write a `bext` TimeReference: session timecode start plus bounce start (#1296) |
| 2026-10-19 | trivial | WAV and AIFF-C Float32 encoders retain finite headroom (#791); whole-file, streaming and bounce regression tests |
| 2026-10-13 | trivial | WAV: empty data chunk with trailing metadata (#466) |
| 2026-10-13 | minor | Fade curvature round-trips in sessions with a zero default for older files. Format version and readiness estimate unchanged |
| 2026-10-10 | major | Created: format inventory against Pro Tools 2026.4.1's declared document types and import/bounce options |

### ADM Broadcast Wave import

**File › Import › ADM Master** inspects RIFF, RF64 and BW64 masters containing
integer PCM, `axml` and `chna` metadata. The preview shows the Broadcast Wave
start when present, the declared iXML timecode rate, and the bed and object
tracks. Import places editable managed copies at the edit cursor or at the
Broadcast Wave timestamp. DirectSpeakers beds follow the session’s speaker
order. Object coordinates become surround automation, with independently
moving channels placed on separate tracks. Import is one undoable edit.

The supported ADM subset covers DirectSpeakers and positioned Objects with
explicit channel assignments. The importer reports unsupported pack types,
ambiguous channel references, nested timed objects and alternative mixes.

Enable **Apply Object Motion Only** to select existing compatible audio tracks.
The operation replaces surround automation over the imported time span and
keeps the destination clips, media and automation outside that span.

At the master’s native sample rate, **Link to Original ADM Master** keeps one
shared file reference. The logical channels stay aligned after saving and
reopening. If the master moves or changes, the project reports the original
path for each unavailable source. A portable **Save Session Copy** collects
the logical channels into managed files while the master is available.

**File › Export › Selected Tracks as ADM Master** prints the selection as
24-bit PCM in BW64. Surround object tracks retain position automation as ADM
metadata. Other selected tracks retain their defined speaker layouts as beds.
The broadcast timestamp uses the selection start and the session timecode
origin. The export opens in a new file and includes the session timecode rate.

**File › Export › ADM Master and Re-renders** writes the master, a 5.1 mix,
and a stereo fold-down from the same printed stems. All three files share the
sample rate, range and broadcast timestamp. A failed delivery leaves previously
existing files intact and removes this delivery’s partial outputs.
