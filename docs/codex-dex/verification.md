# Codex-Dex Linux verification

The Codex-Dex branch has Linux regression evidence for **993** of the [1,000 inventoried workflows](parity.md).
**7** inventory entries remain open.

The Linux engine regression suite passed all 852 unit tests, including the check that command modules use the central filesystem helpers. An additional six integration tests passed for native PTX, sliced WAVE and RX2, and ADM language programmes, including independent rendering with EBU ADM Renderer 2.1.0. The PTX and REX adapters still reject file-scoped automation before invoking an external converter. This regression pass adds no native MPEG-H or Pro Tools reference-app evidence.

The Linux desktop sweep ran 880 unit tests, excluding only the physical GPU test. On the first pass, 877 passed, including the optional speech fixtures, Vulkan CPU shader comparisons and software-fallback checks. Both catalog coverage failures passed after adding the missing Portuguese and Simplified Chinese UI strings for the parity features. The ALSA clock test initially could not spawn its own test binary during a concurrent rebuild. It passed in isolation after the rebuild with the same Vulkan and library settings. Three desktop integration tests passed for WAVE and RX2 import and ADM programme selection. The CPU Vulkan pass does not close DX-790.

DX-333 and DX-711 now have Linux evidence for [native REX slice import and fades](sliced-wave-loops.md#native-rex). Chirashi authors an RX2 from original 48 kHz PCM with three unevenly spaced slices at 90 BPM. The SoundCraft import checks the native table, places editable clips at samples 600, 4,200 and 7,824 in a 120 BPM project, and preserves the authored audio discontinuities when fades are disabled. With 1 ms equal-power fades, the join samples follow the expected curve and the three starts do not move. A saved and reopened project renders the same samples, and neither import changes the RX2 file. The desktop REX import dialog applies the saved 2 ms linear fade defaults and uses the native tempo without requiring a manual override.

DX-200 now has Linux evidence for [editable native PTX import](ptx-interchange.md). A separately built PTX toolkit authors a session with a generated 48 kHz source, a clip at frame 7,200 with a 1,200-frame source offset and length of 9,600 frames, a −6 dB fader and −25% pan. SoundCraft opens the PTX, verifies those values and links the original PCM bytes. A track rename survives a native SoundCraft save and reopen. The PTX output also preserves the edit, media bytes, placement and mixer in the toolkit's separate Python inspection path. DX-201 stays open because no Pro Tools reference installation opened that export.

DX-201 has a reproducible [reference-open package](ptx-interchange.md#prepare-the-reference-open-package) authored directly in SoundCraft rather than imported from PTX. The Codex-Dex CLI exports two generated 48 kHz mono tracks through `file.export_ptx`. A separate Linux inspector checks clip starts of 7,200 and 24,000 samples, source offsets of 1,200 and 2,400 samples, lengths of 15,600 and 8,640 samples, the expected fader and pan values, and both linked WAVs byte for byte. Inspection passes again from the extracted archive in a different directory. The reference-app open is still pending.

DX-203 and DX-204 now have Linux evidence for the [integrated ARA audio editor](ara-editor.md). An original CLAP test editor opens a native X11 window and reads a selected stereo clip at nonzero source and timeline offsets. It reads both ends of the source out of order in 32-bit and 64-bit modes. A normal trim updates its source offset, timeline start and duration without changing the source identifier, PCM or WAV bytes. A keyboard edit in the native window halves the audition gain. The actual Linux playback callback produces the same exact edited stereo samples after saving, reopening in a fresh app and explicitly reconnecting the editor to the original source. This verifies ARA audition, not processing on the ordinary timeline or compatibility with proprietary editors.

DX-263 now has Linux evidence for [tempo and beat-phase following](tempo-sync.md). A separate Pure Data application sends paired OSC phase updates and changes its tempo from 120 to 180 BPM. The native SoundCraft callback renders audible source audio within one eighth of a quarter note of the peer phase at both rates after settling. Disconnect restores normal speed and releases playback without changing the session tempo map, undo history, edit selection, or an unrelated open session. This evidence is for the documented local OSC profile, not Ableton Link.

DX-430 and DX-800 now have Linux evidence for [hardware sample clock controls](hardware-sample-clock.md). An instrumented ALSA device uses the same enumerated, Boolean, and integer control API as the production backend. The desktop selects an external reference and reports waiting, lock at the measured rate, and loss after the incoming pulses stop. For output, an independent follower counts rising edges from the device at 48 and 96 kHz and sees no edges after disabling the generator. The desktop selects the project rate, which is distinct from the incoming reference rate. A rejected output rate preserves the prior clock. These tests exercise an instrumented device and are not physical Word Clock certification.

DX-556 now has Linux evidence for [named auxiliary audio endpoints](auxiliary-audio-endpoints.md). An isolated ALSA configuration opens the primary output, an independent auxiliary output, and a separate virtual auxiliary input at the same time. The primary and cue output files contain different expected PCM with no crossfeed. The mixer input menu selects the named hardware path even if an output bus has the same name. The take planner resolves that input and the saved stereo WAV contains the generated auxiliary signal on both channels. Both auxiliary endpoints reopen under their configured names, then pass the same recording and playback checks. This verifies the Linux virtual device backend, not hardware clock synchronization.

DX-472 now has Linux evidence for a [TCP OSC control surface](network-control-surface.md). A separate socket peer identifies itself, advances from an eight-strip bank to a two-strip bank, and updates the mapped fader. The mixer sends the updated level and later software fader changes back to the peer. A late input from the old bank cannot change the new track, and disconnect is visible without altering the mixer. This evidence uses the documented OSC profile with a simulator, not EUCON.

DX-123 and DX-779 now have Linux evidence for [external picture output](external-picture-output.md). The Video window connects to a separate software receiver over a real loopback TCP socket. The receiver accepts the raster, frame rate, and color space before receiving the original generated frames in order. It acknowledges the frames, renegotiates to Display P3 on the same connection, and sees the expected red-patch values while the desktop viewer still shows the original sRGB pixels. After the receiver drops the connection, the UI reports the interruption and the receiver accepts the current and next frames without restarting transport. A standalone receiver executable also emits exact RGBA from an independent sender. This evidence covers the software monitor backend, not a vendor capture card or genlock device.

DX-048–050 and DX-752–755 now have Linux evidence for [local stem separation](stem-separation.md). The original openly licensed model separates a generated sustained tone from impulses at their original sample positions. The three results reconstruct the input, and tonal correlation and transient isolation are checked against the original signals. The desktop audition sends one result and then two synchronized results to the real playback callback, including after a seek, without changing the edit or undo history. A pointer drag lands two exact stem sources on existing compatible tracks without creating tracks. A separate operation places all three on new tracks at a nonzero selection start and one undo removes them. An original generated WAV opens without creating a project, and a placed stem still renders after clearing the cache, saving, and reopening. The model separates sustained, transient, and residual material, not named instruments or vocals.

DX-034 and DX-943 now have Linux evidence for [local virtual MIDI outputs](midi-loopback.md). The native MIDI worker delivers a clip's note-on and note-off to an actual loopback socket on the selected channel, with no events at the unselected receiver. Two live Beat Clock receivers observe the configured relative timing of a 2,400-sample offset. Removing the first port sends it Stop while the second continues receiving pulses without a transport restart. A desktop test drives the second destination field and applies it without replacing the first port or its saved offset. The loopback protocol provides actual local endpoints without an ALSA sequencer, which this runner does not have.

DX-162 and DX-163 now have Linux evidence for [inline hardware inserts and per-path delay compensation](hardware-inserts.md). The native playback callback emits a dry impulse on dedicated outputs and accepts an attenuated, delayed return through its capture ring. A later phase-invert insert processes that return, with no dry copy in the monitor mix. Saving and reopening preserves the routing and latency. An incomplete return is silent without falling back to another input. Two separate stereo paths have measured fixture delays of 64 and 141 samples. Without compensation their impulses are 77 samples apart. With compensation both reach the same frame and the mixer reports 77 samples of added delay on the faster path only. A desktop test checks the assignment and availability text. There was no physical interface attached to this Linux runner.

DX-180 through DX-184 now have Linux evidence for [per-track collaboration](project-collaboration.md#share-and-review-audio-tracks). Two authorized clients synchronize selected audio playlists through the native loopback service. After a host restart, the recipient receives just the selected excerpt's PCM, without the private track or the private parts of their shared source file. Two placement-only updates transfer no audio chunks. Applying one revision updates its bound track while the other track stays at its prior placement. A transfer request and approval let the new owner publish and reject the former owner's write. Divergent placements are visible side by side in the desktop review. Choosing either version preserves the unchosen edits in an inactive comparison track. This evidence is for an active sample-based audio playlist, not a complete mixer or session transfer.

DX-175 through DX-179, DX-185, and DX-956 now have Linux evidence for [account-based project collaboration](project-collaboration.md). Separate authenticated clients use a real native loopback host with a private persistent store. An invitation can be used once by its named recipient and exposes only the intended project. Revoking a pending invitation leaves existing members untouched. Removing a participant rejects both synchronization and publication without blocking another authorized participant. A desktop project-list test leaves only the chosen membership and preserves the owner's and another collaborator's access. Project messages remain isolated and survive a host restart. Two contributors publish generated tempo and meter changes and review ordered history that identifies the authors and a rejected stale submission. Applying the reviewed revision changes musical positioning without sending or modifying private audio clips. These tests do not claim remote-host deployment, track revision exchange, or private audio synchronization.

DX-437 and DX-438 now have Linux evidence for [linked solo and a dedicated picture follower](linked-transport.md). Two authorized sessions with different track IDs match soloed tracks by name and type. The follower's playback callback isolates the linked voice, keeps its own saved backing-track solo, falls back to the local mix on an ambiguous name, and plays the originally soloed backing track after unlink. A separate picture-only peer opens an original 24 fps H.264 movie and presents decoded frames 12 and 39 after the leader starts at sample 24,500 and locates to 78,500. The follower holds the stopped position and its real playback callback stays silent with an audible local fixture track. These tests use native loopback connections between independent sessions, not separate physical machines.

DX-435 and DX-436 now have Linux evidence for [linked transport and opt-in playback selection](linked-transport.md). Two independent desktop sessions use actual loopback TCP and mutual pairing. The follower starts from sample 120,000 at timecode 01:00:02:12, advances, and locates to 01:00:09:00. It follows Stop and no longer follows Play after explicit unlink. Playback bounds match when both sessions enable sharing, while the follower's separate edit selection stays intact. Turning sharing off on either endpoint keeps the follower's independent bounds. Wrong pairing codes and mismatched frame rates never start a follower. This evidence covers the native loopback link, not synchronization over a live cross-machine tunnel or an external clock.

DX-675 and DX-977 now have Linux evidence for [independent DSP route budgets and recovery](tracking-dsp.md). The real playback callback with an instrumented backend exhausts a secondary output on one armed track and a send on another while their allocated counterparts continue to carry the expected PCM. Each denied destination is silent. The output alone recovers when output capacity returns, including DSP inheritance on its auxiliary return. The send recovers only when send capacity returns. The saved bindings and activation flags remain intact. Desktop tests verify the reason and destination are accessible on the affected controls and that the failure text clears on recovery. The insert regression independently exercises depletion and recovery. No physical DSP hardware is claimed.

DX-674 and DX-975 now have Linux evidence for [backend-aware insert selection](tracking-dsp.md). An instrumented stereo backend advertises Gain but not Invert. The chooser marks only Gain, exposes the two available modes to assistive technology, and prepares no processor while browsing. Invert still inserts normally with the filter off. Selecting Gain from the DSP-only list on an armed stereo track prepares exactly one DSP instance, and the playback callback confirms the active DSP slot and signal. The same backend declines the mono width. A mixer test verifies eligibility against the layout after an occupied insert is replaced.

DX-673 and DX-976 now have Linux evidence for [inherited tracking DSP and insert-capacity reporting](tracking-dsp.md). In the real playback callback, an armed source enables its routed auxiliary insert without changing an independent track. Lowering the instrumented adapter's budget bypasses the affected insert and restoring the budget resumes its processing. Disarming the source releases inherited allocation and restores the original host gain and routing. A mixer test distinguishes direct, inherited, and capacity-bypassed inserts, including the accessible state after recovery. A graph test covers cycles, inactive assignments, and host pins. No sends, outputs, or hardware DSP capacities are claimed by this test.

DX-164, DX-165, and DX-672 now have Linux evidence for [tracking DSP with an instrumented backend](tracking-dsp.md). The playback callback runs an authored pulse first on the host and then through the prepared adapter after record-arm. The host-only inverter is bypassed only during DSP mode. The separately monitored host reverb return remains audible while the adapter processes the tracking path. Disarming restores the original dry PCM and leaves authored bypass flags unchanged. Disconnecting the fixture leaves the host signal intact and reports DSP unavailable. A desktop test checks the unavailable message and the saved host pin. No hardware DSP device is claimed.

DX-840 now has Linux evidence for [monitoring live renderer returns](renderer-returns.md). The desktop test assigns matching stereo and 5.1 tracks to different named returns and marks one feed offline without removing its subscription. The playback fixture feeds timed PCM through the native input ring and checks every sample and channel on both print buses. It verifies independent offline and online transitions and silence for an incomplete device mapping. The engine also checks exact recording channels and profile identity after reopening. The fixture simulates the renderer outputs, not an external renderer device.

DX-418 now has Linux evidence for [automating a track between its bed and object outputs](renderer-bed-object.md). The Renderer controls author switches at samples 137 and 389, inside differently sized mixer blocks. The fixture taps both address buses at once and checks every sample against an unswitched reference, with no direct signal on the other bus. It also checks a fresh locate into the object span, track and global automation bypass, stored points after reopening, and removal of an individual point. This verifies the local input buses, not an external renderer device.

DX-475 now has Linux evidence for [keeping an opted-in audio track transcribed](local-transcription.md). The desktop test turns on the Dialogue track, imports different generated phrases on Dialogue and Guide, and uses the local PocketSphinx model to verify timed words on Dialogue only. After disabling Dialogue and importing another file, the saved words keep their original times and no additional recognition runs. A separate test discards an in-flight result after disabling the track. The engine also verifies that a track sharing the same source does not gain those words and that the saved words remain searchable after reopening.

DX-480 and DX-481 now have Linux evidence for [transcribing and searching external audio in Workspace](local-transcription.md). With no project file open, the desktop test chooses a folder and indexes two independently generated recordings using the local PocketSphinx model. A fresh app without a recognizer reloads both transcripts. The phrase `QUICK, brown fox` displays only `R17.wav`, and the timed results include “quick” at 270–560 ms and “brown” at 560–910 ms. Both app instances keep their original empty session snapshots, and the source files remain byte-for-byte unchanged. The engine also checks canceled refreshes, authorized read and write paths, and invalidation when source media changes.

DX-477 now has Linux evidence for [independent channel transcription](local-transcription.md). The desktop test runs the local speech model on a single stereo source with different generated phrases, delaying the second channel by half a second. Search shows distinct channel labels and the expected timeline positions, while the source and its PCM remain unchanged. Engine evidence covers atomic attachment, channel attribution after reopening, and phrase and sentence operations that follow words on the same channel.

DX-025 now has Linux evidence for [local selected-clip transcription](local-transcription.md). The desktop test sends a trimmed span of original generated speech to the installed PocketSphinx US English model. It finds all nine recognized words at their expected clip-relative positions, then undoes the transcript without changing the source audio or unrelated edits. An engine test also verifies stretch-aware timing and rejects obsolete results when the trim or transcript changes.

DX-842 now has Linux evidence for [choosing ADM program metadata](adm-program-metadata.md). The desktop test selects defaults, the current renderer, and a different saved master. It inspects each private BW64 record, compares PCM, ADM XML and channel assignments byte-for-byte to the legacy export, and verifies the session and donor master remain unchanged. Unreadable program records and destination collisions are refused without writing a file. An independent probe reads seven 24-bit PCM channels, and an XML parse confirms the authored bed, object and changing position.

DX-199 now has Linux evidence for [real-time Bounce Mix](realtime-bounce.md). The desktop selects real-time mode and captures all 9,871 frames at 48 kHz in 0.213 seconds. An actual CLAP fixture doubles signal only in playback mode. Both channels are checked sample by sample against the offline control, including the last partial block. A separate test checks exact frame padding, rules out incompatible options and verifies that canceling preserves an older completed file. The tests use a software clock, not a sound-card loopback.

DX-444 now has Linux evidence for [printing a configured score](score-printing.md). The File menu opens the desktop print dialog, which exposes Flute and Cello and lets the test move through the ordered measure ranges and distinct previews. Printing produces a three-page A4 PDF. Independent Poppler probes confirm the physical dimensions and a 200 dpi grayscale engraving on each page. Canceling a second attempt does not open the destination picker, write another file, or change the accepted print. The tested destination is virtual.

DX-994 now has Linux evidence for [cooperative writer protection](synchronized-session-writer.md). The desktop Open dialog test claims a marker and tells a second client to use Save As. The engine fixture rejects overwrites even with replacement enabled, verifies the second client's separate file and its audio, and checks that the first client can save and revert without losing its claim. After closing the first client, the second reopens the original and saves an edit. The fixture uses two clients on one filesystem, not offline replicas.

DX-098 now has Linux evidence for [importing a program stereo downmix](program-downmix.md). The Renderer test imports a version 1 matrix through the picker, reopens the session, and measures all six speaker routes in the stereo delivery. It checks distinct decibel trims, swapped destinations, a split center, muted LFE, and inverted left surround. The ADM master and discrete 5.1 render remain byte-for-byte identical. Clearing restores the standard matrix.

DX-471 now has Linux evidence for [keeping live preamp gain on open](preamp-recall.md). The Setup › I/O test opens a second saved project with different gains and bindings, keeps the gain on the same Mock Preamp device channel, reports the effective value, and verifies that the file is unchanged. An uninitialized channel uses its saved value, and turning preservation off restores regular recall. No physical hardware is claimed.

DX-443 now has Linux evidence for the [Score editor grand-staff split](score-staff-split.md). The test moves a rendered middle-C note head from treble to bass by changing the written pitch threshold from 60 to 61. The stored MIDI and instrument audio remain identical, and the custom split survives reopening. This is an editor display setting, not a change to export layout.

DX-473 now has Linux evidence for [MIDI surface feedback](midi-surface-feedback.md). A simulated surface receives the software fader CC on its mapped channel and strip. Loopback leaves the precise software level unchanged, and a manually moved control updates the DAW without sending the originating control a reply. The runner has no ALSA sequencer, so this is simulated-device evidence, not a physical surface test.

DX-479 now has Linux evidence for [splitting at transcript boundaries](transcript-editing.md). The Transcript buttons apply sentence or annotated speaker boundaries in the selected edit range across two clips, preserve locked and overlapping untranscribed clips, and undo the entire operation in one edit.

DX-478 now has Linux evidence for spotting a transcript phrase. Choose the first result and a word count, then choose an audio track and position. A two-word test verifies the source offset and placed length, unchanged source media and clip, rejection of an occupied destination, and undo.

DX-476 now has Linux evidence for correcting a selected word in the Transcript window. The keyboard-accessible correction field edits the text only. Engine tests check stale results, undo and redo, both word endpoints, and unchanged audio after reopening the session.

DX-422 now has Linux evidence for [local headphone calibration](headphone-calibration.md). The Renderer UI test loads and clears an authorized synthetic calibration and checks its preference round-trip without editing the document. Playback of a generated object proves the measured far-ear delay and gain change, while the authored session and ADM master remain byte-for-byte identical. The test uses a simulated stereo device.

DX-547 now has Linux playback evidence. A generated 5.1 session is bundled and reopened, the monitor path is remapped to a local stereo pair, and the output callback is checked for surround fold-down, placement on a non-default physical pair, and channel order. Delivery assignments and the six-channel offline bounce remain unchanged. The test uses a simulated device, not physical audio hardware.

The preceding pass adds Linux evidence for six rows: `DX-093`, `DX-421`, `DX-467`, `DX-469`, `DX-470` and `DX-474`. Setup › I/O now has a dedicated audition path, input rows bind and release the simulated preamp, the mixer strip exposes linked preamp gain beside digital trim, and the MIDI surface panel banks a limited surface and names the tracks in the current bank. Playback tests prove dedicated audition output, independent stereo and 5.1 monitor layouts, and height automation in playback and bounce; the height trajectory points are drawn through the automation command, and engine and egui-kittest tests drive the audition, preamp and bank controls. `DX-499` and `DX-589` remain backed by `take_placement_preferences_apply_overlap_preservation`, which moves their actual preference controls and applies the resulting commands. `DX-418` stays open because the mixer has no timed bed/object renderer switch lane; `DX-840` stays open because renderer output feeds are not implemented; `DX-943` stays open because this runner has no ALSA sequencer or virtual MIDI port to prove two live destinations. The download table still points at `078eb188`; refreshing it belongs to the parity-completion packaging pass.

The previous pass added Linux evidence for nineteen rows: `DX-029`, `DX-032`, `DX-033`, `DX-196`, `DX-213`, `DX-270`, `DX-419`, `DX-427`, `DX-464`, `DX-549`, `DX-550`, `DX-650`, `DX-886`, `DX-901`, `DX-903`, `DX-937`, `DX-944`, `DX-945` and `DX-995`. The engine, mix, playback and egui-kittest suites cover explicit stereo input-path capture and reopen, direct-monitoring capture suppression, interface and MIDI record-delay compensation, pre-punch material extension, split-mono bounce isolation, non-destructive waveform repairs, two-track shuttle auditioning with keyboard-selected speeds, independent second piano rolls, delivery-group monitoring, monitor-path remapping, automatic output-channel assignment, output fan-out and lower-order Ambisonics subpaths, track-preset media and placement offsets, multiple MIDI surfaces, mappings and bank fill. UI preferences and Setup panels drive the delay and fan-out controls; the surface panel selects which bound surface to edit, changes its chart and strip range, and can bind another port at the next free range. Surface binding evidence comes from engine, simulated-device and egui-kittest tests, not a physical controller. `DX-034` and `DX-943` stay open: the Linux runner has no ALSA sequencer, so their simulated receivers and clock destinations do not prove a real virtual MIDI port. `DX-547` was reopened after review: `setup.io_monitor_remap` stores the local designation and moves the master route, but playback does not consume `io.monitor_output`, so no monitored render is routed through the designated pair yet.

An earlier pass closed thirty previously open workflows across transport capture, take preservation, metering, edit navigation and MIDI/score structure. The count-in, prepare/cancel recording, independent rolls, draggable pre/post-roll timeline markers, punch crossfades, loop-pass playlists, fully covered material, TrackPunch eligibility and arming, Auto Input punch boundaries, per-insert gain reduction, selectable meter source, per-track monitor levels and their link, all eight pinned-height policies, color rules, fast navigation, wheel snapping, retrospective MIDI, SysEx capture, per-editor MIDI hiding and note-accurate collapsed-folder activity all have local Linux tests. The compiled egui-kittest UI tests exercise the transport panel, mix strip, edit layout and roll markers, TrackPunch eligibility, meter source, monitor link, MIDI/score editors and collapsed folder; the engine, mix and playback tests use generated audio and synthetic MIDI. Preference widgets for punch crossfades and DestructivePunch minimum length share the command payloads covered by those engine tests. Monitor trims are applied only to listening paths, so offline bounces and track captures keep the delivered levels. No hardware device, download build or CI run is claimed by this batch.

This pass closes most of the local I/O configuration and route-discovery cluster. Setup › I/O now stores named recording inputs with generated mono subpaths, keeps independent input and output width defaults, and applies a checked per-channel order to an existing output path; take planning reads the parent or subpath channels and refuses a path narrower than its track or beyond the device, and the mix stage places each logical signal on its reassigned physical connector. The open flow raises the route-review panel for missing physical destinations and offers a direct Main repair, whose warning clears without touching other broken routes. Thirteen new tests and a stronger surround-monitor remap test cover the compiled panel, the input and output route menus, a mock six-channel backend, and saved channel orders. `DX-549` now has engine evidence for automatic output-channel assignment up to an eight-channel interface's capacity, and the monitor-remap test covers layout fold-down bookkeeping while `DX-547` stays open; `DX-556` remains open because it needs auxiliary host endpoints with actual virtual devices. The current pass adds the captured stereo take and parent-path evidence that `DX-029` and `DX-550` needed.

Earlier evidence added native Linux UI evidence for six scene-composition workflows through Window › Sketch: creating and reopening a documented `.scsketch` file, quantized cell launch, row-wide scene launch, recording a generated input into an empty cell and relaunching it, persistent ordered/repeated scene sequences, and placing a cell at the edit cursor. Thirteen new tests cover these workflows; the scene commands, Sketch window, playback-request handoff and their UI catalog keys are the changed surfaces. The cell-recording pass uses its own capture clock, so it does not claim a hardware input device. Earlier evidence covers score extra bars, numbered pages and straight swing; playback-engine I/O recall; matching-take splitting; half-speed recording and separate rolling takes; session recovery with plug-ins disabled; MIDI editing and instrument controls; saved I/O maps and project cache settings; and audio effects. Stereo headphone rendering passed an independent decode and energy check for both channels. An independent ADM parser also verified the authored object metadata in the exported file.

The full native Linux desktop and CLI build at `219238c2` passed an Xvfb playtest. It reopened an
11-track project, exercised automation and range selection in the MIDI and Score editors, and tiled
the native Edit and Mix windows on both axes. Independent FFmpeg probes checked the 48 kHz WAV and
MP3 bounces. All 471 regression checks passed at `9ed904aa`, which updates only desktop test
fixtures from the native build source. Both revisions are included in merge `0a835a53`, which
synchronized all 129 incoming `main` commits. Tests use generated audio, video, and MIDI. Selected
timing and input tests use simulated devices.
[Main branch synchronization](https://github.com/tomasedisonn80/Protools/pull/1)

This batch added fourteen native Linux tests covering ten workflows and the preference/panel surfaces behind them.
Track and master meters now have independent peak or integrating types with a persisted link,
shapeable release and integration windows, a calibration reference, configurable colour breaks,
and finite/infinite/disabled peak-hold and clip indications. The Preferences > Metering page edits
the profile and the transport and main-output meters draw with it. The Setup I/O panel shows the width
conversion for each output path and clears it when widths match again, and output route menus list
outputs, busses and the main path in the saved type/width organization while every row resolves to
the same route.
The freeze module's `aux.rs` was renamed to `auxiliary.rs`, a reserved device name on Windows
that made Windows checkouts of every build fail.


| Inventory ID | Workflow | Passing Linux regression |
| --- | --- | --- |
| DX-001 | Export a selected edit as linked-media AAF | `export_selected_aaf_keeps_sample_positions_offsets_and_linked_channel_order` |
| DX-002 | Open AAF with embedded audio media | `imports_embedded_aaf_without_sidecars_with_exact_edits_and_pcm` · `refuses_missing_or_truncated_referenced_aaf_essence_transactionally` |
| DX-003 | Bring AAF sequences with mixed media rates into one session | `mixed_rate_aaf_media_preserves_edit_positions_offsets_and_pitch` · `rust_reader_imports_mixed_rate_aaf_and_saves_converted_media` |
| DX-004 | Import AAF transitions as editable audio crossfades | `aaf_imported_dissolve_is_audible_and_its_boundary_can_be_nudged_and_undone` |
| DX-005 | Import AAF clip gain | `rust_reader_imports_constant_gain_as_a_single_editable_clip_adjustment` |
| DX-006 | Import legacy OMF audio edits | `omf_imports_embedded_and_linked_pcm_edits_with_source_offsets_and_one_undo` · `omf_rejects_unsupported_transitions_without_appending_any_tracks` |
| DX-007 | Deliver edited tracks as OMF | `grouped_bento_directory_preserves_heap_across_block_boundaries` · `grouped_bento_refuses_truncated_and_cross_block_directory_operations` · `omf_exports_selected_edits_order_offsets_and_relative_media_manifest` |
| DX-008 | Bounce a mix directly to MP3 | `bounce_mix_browses_to_mp3_and_delivers_the_selected_stereo_audio` |
| DX-009 | Import an ADM broadcast WAV as editable bed and object tracks | `adm_import_maps_interleaved_bed_and_object_audio_and_reopens_motion_lanes` · `adm_chna_conflict_is_reported_without_changing_the_session` |
| DX-010 | Deliver an ADM master with audio and object metadata | `adm_export_preserves_sound_channel_order_motion_and_the_broadcast_start` |
| DX-011 | Create a session from a reusable template | `saved_template_creates_independent_projects_with_routing_and_groups` |
| DX-012 | Create a new track from a saved track preset | `new_tracks_creates_the_saved_kind_and_width_from_a_preset_in_one_edit` |
| DX-013 | Recall inserts alone from a track preset | `recall_preset_inserts_replaces_only_the_chain_and_undo_restores_parameters` · `inserts_selector_recalls_only_the_saved_chain_on_its_own_track` |
| DX-014 | Recall sends alone from a track preset | `recall_preset_sends_maps_saved_paths_and_rejects_missing_destinations_atomically` · `send_selector_recalls_only_the_saved_sends_on_its_own_track` |
| DX-015 | Find saved track presets by tag | `workspace_preset_tags_search_exact_metadata_within_the_read_scope` · `the_workspace_finds_only_presets_with_the_saved_tag_after_restart` |
| DX-016 | Preview an audio file before importing it | `workspace_preview_decodes_a_bounded_prefix_and_requires_read_access` · `a_canceled_workspace_preview_never_reaches_the_device` · `the_workspace_plays_switches_and_stops_file_audio_without_editing_the_project` |
| DX-017 | Search a media workspace by filename | `workspace_filename_search_finds_nested_media_and_skips_an_unreadable_folder` · `workspace_filename_search_is_bounded_and_cancellation_discards_partial_results` · `superseded_or_canceled_workspace_search_completions_never_publish` · `the_workspace_finds_recursively_matching_media_files` |
| DX-018 | Rename multiple selected tracks in one operation | `numbered_track_rename_keeps_routes_and_clips_and_undoes_once` · `numbered_track_rename_previews_the_session_order_and_applies_once` |
| DX-019 | Rename multiple existing audio clips by a shared rule | `batch_names_use_the_rule_without_changing_source_or_unselected_clips` · `batch_rename_from_clip_list_uses_the_multi_selection` |
| DX-020 | Rename multiple markers by a shared rule | `numbering_the_selected_ruler_markers_previews_and_saves_names_without_moving_locations` |
| DX-021 | Crossfade loop boundaries while creating an audio loop | `loop_crossfades_smooth_each_splice_without_moving_the_loop_end_and_undo_in_one_step` · `unloop_removes_a_short_crossfaded_first_repetition` |
| DX-022 | Stretch percussion while retaining distinct onsets | `rhythmic_audio_stretch_repositions_attacks_without_smearing_them_or_retuning_the_tail` |
| DX-023 | Stretch monophonic material with a source-appropriate method | `monophonic_elastic_properties_and_stretch_drag_keep_the_voiced_melody_and_its_rest` |
| DX-024 | Correct a clip's pitch without changing its length or replacing its original audio | `pitch_shift_changes_pcm_and_reopens_with_a_restorable_original_source` |
| DX-025 | Transcribe a selected audio clip | `selected_clip_transcribes_original_speech_with_local_model_without_editing_audio` · `source_snapshot_maps_stretched_word_times_and_refuses_a_stale_audio_span` |
| DX-026 | Search a transcript and place the edit cursor at a result | `repeated_transcript_search_goes_to_the_second_word_after_moving_its_clip` |
| DX-027 | Use an external sidechain to control a dynamics insert | `compressor_key_assignment_is_undoable_and_follows_its_insert_slot` · `external_compressor_key_ducks_program_without_summing_the_key_bus` · `compressor_key_selector_connects_an_external_bus_and_restores_internal_detection` |
| DX-028 | Compensate latency on the sidechain route | `sidechain_delay_keeps_gain_reduction_on_the_program_event` |
| DX-029 | Map a named recording input path to explicit hardware channels | `explicit_named_input_channels_keep_stereo_order_after_save_and_reopen` |
| DX-030 | Reuse an I/O configuration in another session | `io_profile_round_trip_preserves_existing_routes_and_rejects_conflicting_path_layouts` |
| DX-031 | Temporarily deactivate a shared I/O path while retaining track assignments | `an_output_path_deactivates_and_reactivates_with_its_track_assignments_intact` · `deactivating_a_shared_output_path_silences_it_and_reactivating_restores_both_sends` · `an_output_path_toggles_active_from_its_setup_row_without_moving_the_route` |
| DX-032 | Suppress duplicate software monitoring during hardware-direct monitoring | `direct_monitoring_suppresses_automatic_software_monitoring_without_disarming_record` · `direct_monitoring_suppresses_only_the_monitor_copy_and_still_records_the_input` |
| DX-033 | Compensate the timeline position of a recording for interface delay | `input_delay_compensation_puts_a_late_impulse_on_its_played_timeline_position` · `record_delay_preferences_drive_their_controls_and_apply_the_commands` |
| DX-034 | Play a MIDI clip through an external device on a chosen channel | `loopback_midi_receiver_gets_a_clips_notes_and_releases_on_the_selected_channel_only` |
| DX-035 | Send tempo-following MIDI Beat Clock to a chosen destination | `native_callback_sends_twenty_four_clocks_per_beat_only_to_the_named_receiver` |
| DX-036 | Disable MIDI Thru while continuing to capture input | `disabling_midi_thru_silences_the_keyboard_without_interrupting_the_take_or_clip` |
| DX-037 | Start a MIDI take on the first incoming note | `a_desktop_midi_take_waits_and_places_the_triggering_note_on_the_insertion` |
| DX-038 | Add MIDI to existing material in Merge mode | `a_desktop_midi_take_overdubs_or_replaces_the_original_note_using_the_transport_mode` |
| DX-039 | Keep separate MIDI takes from successive recording loop passes | `a_desktop_midi_loop_take_keeps_each_round_on_its_own_playlist` · `loop_rounds_are_selectable_takes_with_their_own_notes_and_timing` · `multiple_loop_wraps_in_one_callback_are_all_delivered_to_the_take` |
| DX-040 | Apply one MIDI playback timing offset across the session | `global_midi_playback_offset_adds_to_two_track_offsets_without_moving_audio_or_clips` · `global_midi_playback_offset_applies_a_signed_sample_value` |
| DX-041 | Deliver a movie that contains the edited picture and bounced mix | `edited_movie_delivery_keeps_picture_cuts_and_pcm_cue_aligned` |
| DX-042 | Open DNxHD picture in a supported container | `dnxhd_mov_import_decodes_numbered_frames_and_reverse_seeks` |
| DX-043 | Open DNxHR picture in a supported container | `dnxhr_mov_import_preserves_two_rasters_during_forward_and_backward_seeks` |
| DX-044 | See when video playback misses a frame | `a_slow_video_presenter_counts_expired_frames_and_clears_with_the_keyboard_or_on_play` |
| DX-045 | Read field-recorder metadata in a source listing | `polyphonic_wave_production_tags_survive_portable_session_reopen` · `invalid_ixml_does_not_block_decoding_the_wave` · `clip_list_shows_saved_field_recorder_tags_from_a_polyphonic_wave` |
| DX-046 | Replace a guide clip with the matched source channel | `selects_the_matching_take_and_replaces_its_channel_at_the_original_edit_clock` · `omits_recordings_without_a_clock_or_without_the_full_synchronized_edit` · `guide_dialog_returns_the_explicit_recording_and_named_channel` |
| DX-047 | Expand a guide edit to new tracks for its production microphones | `expands_two_takes_to_named_microphone_tracks_without_changing_the_guide_comp` · `expansion_dialog_keeps_a_recording_choice_per_guide_edit` |
| DX-048 | Separate a timeline selection into constituent stems | `original_stem_model_isolates_sustained_tone_and_broadband_impulses_without_shifting_time` · `stem_selection_stays_intact_and_three_aligned_tracks_undo_together` |
| DX-049 | Audition individual separated stems before committing them | `stem_window_auditions_individual_stems_and_a_synchronized_subset_through_a_seek` |
| DX-050 | Place separated stems on aligned new tracks in one operation | `stem_selection_stays_intact_and_three_aligned_tracks_undo_together` |
| DX-051 | Record and play per-note MIDI polyphonic expression | `an_expressive_take_replays_equal_pitches_as_independent_member_voices` |
| DX-052 | Edit a recorded note's expression together with that note | `moving_and_deleting_an_expressive_note_keeps_other_members_and_restores_the_take_on_undo` · `piano_roll_moves_and_deletes_only_one_expressive_notes_member_events` |
| DX-053 | Automatically distinguish alternate audio takes by color | `color_loop_takes_is_a_keyboard_operable_options_checkbox` · `recorded_loop_colors_are_drawn_in_their_own_playlist_lanes` · `colored_loop_passes_keep_distinct_playlist_colors_after_reopen` |
| DX-054 | Start playback from an independent point while preserving a loop and edit selection | `independent_dynamic_start_enters_the_native_loop_without_moving_either_selection` |
| DX-055 | Record at half speed | `half_speed_recording_saves_continuous_device_samples_and_plays_an_octave_higher` |
| DX-056 | Punch recording in and out per track while the transport rolls | `two_rolling_track_punches_write_only_their_own_callback_intervals` · `overlapping_unfinished_track_punches_recover_at_independent_starts` |
| DX-057 | Start playback in sync with incoming MIDI Timecode | `quarter_frames_require_order_and_compensate_across_the_drop_frame_boundary` · `online_transport_waits_for_its_midi_timecode_and_starts_at_the_decoded_position` |
| DX-058 | Generate MIDI Timecode tied to the session position | `native_timecode_output_advances_from_session_origin_and_reanchors_after_locate` |
| DX-059 | Follow MIDI Machine Control from a selected controller | `machine_control_accepts_only_complete_universal_commands_on_open_connections` · `machine_control_plays_and_stops_only_from_the_selected_source_and_device` |
| DX-060 | Use Touch/Latch so the main fader returns while sends keep writing | `automation_touch_latch_releases_main_fader_while_send_writes_to_stop` |
| DX-061 | Prime selected Latch controls before starting playback | `automation_latch_prime_starts_only_prepared_sends_and_stop_clears_them` |
| DX-062 | Audition an automation value before committing it | `automation_fader_preview_auditions_cancels_and_commits_one_edit` |
| DX-063 | Capture automation values and write them at a different timeline position | `captured_automation_writes_only_saved_controls_at_the_new_range` · `appending_shown_automation_replaces_only_the_same_saved_control` |
| DX-064 | Suspend writing for one automation type during playback | `automation_write_enable_disarms_one_type_without_interleaving_or_stopping_the_other` |
| DX-065 | Control the mixer from a dedicated MIDI surface | `midi_surface_dispatches_fader_and_transport_to_the_control_channel_from_its_port_only` |
| DX-066 | Preview an offline audio effect before rendering | `offline_effect_audition_is_a_transport_request_without_a_session_edit` · `audition_monitors_the_offline_effect_then_returns_to_the_playing_session` |
| DX-067 | Retain processed source handles for subsequent trim edits | `rendered_audiosuite_handles_can_be_exposed_by_both_trim_edges` · `reverse_swaps_asymmetric_handles_around_the_same_visible_clip` |
| DX-068 | Render processed audio into the source list while keeping the timeline unchanged | `a_source_only_generator_leaves_audio_under_the_selection_intact` · `audio_render_can_add_a_reusable_file_without_replacing_the_selected_clip` |
| DX-069 | Process a selected range as a continuous audio file | `continuous_audiosuite_delay_carries_the_first_clip_into_the_gap_and_keeps_exact_selection_bounds` · `continuous_output_refuses_to_replace_locked_audio_but_can_render_it_to_the_clip_list` |
| DX-070 | Use a compatible third-party insert for an offline render | `audiosuite_renders_hosted_clap_gain_and_compensates_its_changed_latency` · `audiosuite_host_refusal_and_a_late_processing_error_leave_the_session_untouched` |
| DX-071 | Delay a track by an exact number of samples with an insert | `time_shift_uses_the_configured_sample_delay_from_the_first_stereo_block` |
| DX-072 | Load an impulse response into a convolution reverb | `convolution_reverb_routes_and_restores_a_stereo_impulse_response` · `realtime_prepares_a_new_convolution_only_when_the_response_changes` · `impulse_response_editor_announces_loaded_and_missing_media` |
| DX-073 | Compress selected frequency ranges independently | `registered_multiband_compresses_each_selected_band_and_preserves_other_tones` · `neutral_crossovers_sum_at_unity_including_both_split_points` · `multiband_insert_editor_exposes_independent_settings_and_the_mix_uses_them` |
| DX-074 | Route frequency bands independently to downstream tracks | `band_splitter_routes_in_the_native_editor_and_meters_independent_aux_returns` |
| DX-075 | Apply a configurable guitar amplifier stage to direct input | `guitar_amplifier_changes_harmonics_and_recalls_all_controls` |
| DX-076 | Process an already amplified signal through a standalone cabinet stage | `cabinet_filters_a_standalone_signal_and_bypass_preserves_the_rest_of_the_chain` |
| DX-077 | Apply tape-style saturation with independent bias and speed controls | `saturator_tape_speed_changes_high_frequency_response_without_moving_drive_or_level` |
| DX-078 | Learn an instrument parameter from a hardware MIDI controller | `instrument_cutoff_learns_one_device_channel_and_cc_and_recalls_after_reopen` |
| DX-079 | Save and recall named clip effect presets | `named_clip_effects_preset_recalls_eq_and_dynamics_in_a_different_reopened_session` |
| DX-080 | Save an independent session copy at a different sample rate | `save_session_copy_dialog_resamples_audio_and_reopens_at_the_selected_rate` |
| DX-081 | Save a session copy containing only its active playlists | `active_playlists_copy_opens_without_the_source_project_or_alternate_audio` · `an_active_playlists_copy_can_restore_a_pitch_corrected_take` · `a_keyboard_selected_copy_option_saves_the_active_playlist` |
| DX-082 | Import a donor track into an explicitly chosen existing track | `session_data_replaces_selected_track_playlists_as_one_undo` |
| DX-083 | Choose which track attributes to bring in from another session | `session_data_import_can_replace_only_the_insert_chain` |
| DX-084 | Save and recall a custom fade recipe | `named_fade_preset_reloads_into_a_fresh_dialog_and_applies_the_saved_recipe` |
| DX-085 | Change the shape of multiple existing crossfades without resetting their lengths | `fades_dialog_reshapes_selected_crossfades_in_one_undo_without_changing_lengths` |
| DX-086 | Audition an alternate playlist while preserving the active comp | `alternate_playlist_lane_audition_keeps_other_tracks_audible_and_stop_restores_the_comp` |
| DX-087 | Edit a clip directly in an alternate playlist lane | `dragging_a_clip_within_its_alternate_lane_keeps_the_comp_and_survives_reopen` |
| DX-088 | Filter alternate playlist lanes to takes that intersect the edit selection | `alternate_lanes_can_follow_the_current_edit_range_without_editing_contents` |
| DX-089 | Link a selected stereo send's pan to the track's main pan | `one_stereo_send_follows_the_main_panner_without_moving_the_other_send` · `linked_send_meter_reads_each_panned_span_and_its_own_mute_gate` |
| DX-090 | Move linked stereo track panners together or in opposite directions | `stereo_pan_link_moves_the_other_channel_together_or_opposite` |
| DX-091 | Assign a track output directly to multiple paths | `direct_output_chooser_fans_out_compensated_pcm_and_removes_only_the_clicked_path` |
| DX-092 | Route a source as an individually addressable audio object | `two_addressed_objects_render_separate_dry_pcm_and_reopen_on_the_same_inputs` · `renderer_object_output_selector_routes_two_tracks_to_distinct_inputs` |
| DX-093 | Edit a 3D trajectory over time for one audio object | `height_trajectory_points_are_drawn_through_the_automation_command` · `height_automation_trajectory_moves_energy_upward_in_playback_and_bounce` |
| DX-094 | Organize immersive beds and objects into delivery groups | `a_named_delivery_group_keeps_its_bed_object_and_adm_identity_through_save_and_rename` |
| DX-095 | Monitor a spatial mix binaurally on headphones | `binaural_headphones_render_distinct_directions_without_altering_the_authored_mix` · `renderer_headphone_downmix_is_available_in_the_monitor_and_persists_on_reopen` |
| DX-096 | Store a per-object binaural render setting for delivery | `adm_round_trips_independent_headphone_metadata_for_two_object_channels` · `the_panner_sets_and_clears_headphone_delivery_modes_independently` |
| DX-097 | Render a selected set of objects to a separate delivery mix | `the_renderer_writes_the_chosen_delivery_group_and_leaves_other_object_pcm_out` |
| DX-098 | Apply an imported immersive trim and downmix configuration | `imported_program_downmix_routes_and_trims_each_delivery_speaker_without_altering_the_master` |
| DX-099 | Keep reference tracks visible when scrolling the edit window | `pinning_from_the_track_header_keeps_reference_visible_on_the_shared_timeline` |
| DX-100 | Move keyboard focus between pinned and scrolling tracks | `keyboard_switch_focuses_operable_headers_in_both_edit_track_regions` |
| DX-101 | Recall favorite media folders | `workspace_favorite_folders_survive_restart_and_an_unavailable_favorite` |
| DX-102 | Build a media catalog combining files from multiple roots | `workspace_catalog_round_trips_references_from_two_roots_and_removes_only_the_entry` |
| DX-103 | Save a media search result as a catalog | `workspace_saves_search_results_as_a_named_catalog_and_reopens_the_original_membership` |
| DX-104 | Filter media by technical properties | `workspace_combines_audio_properties_and_reports_unknown_metadata_separately` · `the_workspace_combines_stereo_and_sample_rate_and_labels_unavailable_metadata` |
| DX-105 | Tag audio assets and query by tags | `workspace_persists_catalog_tags_and_finds_only_assets_matching_inclusions_and_exclusions` |
| DX-106 | Apply a metadata change to multiple media assets | `workspace_applies_one_catalog_comment_to_three_selected_assets_and_preserves_other_metadata` |
| DX-107 | Inspect a waveform in the browser before opening the asset | `workspace_draws_different_waveforms_and_reloads_a_replaced_file` |
| DX-108 | Audition a library loop in sync with the session tempo | `workspace_auditions_a_declared_loop_at_its_own_tempo_and_then_on_the_session_downbeat` |
| DX-109 | Search selected roots for missing session audio | `missing_audio_search_finds_nested_candidates_only_in_chosen_roots_and_reports_unresolved` |
| DX-110 | Resolve an ambiguous relink with explicit candidate selection | `audio_relink_requires_a_selected_approval_and_reopens_with_the_verified_audio` |
| DX-111 | Copy an external media source into the open session and switch its link | `collecting_a_shared_external_source_preserves_playback_after_save_and_reopen` |
| DX-112 | Inspect and cancel a pending media task from one window | `task_manager_shows_real_media_copy_progress_and_cancels_without_publishing_partial_output` |
| DX-113 | Defer background media work while playback is active | `task_manager_defers_a_running_copy_and_pending_media_during_session_playback_then_resumes_on_stop` |
| DX-114 | Save and recall a workspace column layout | `workspace_saves_hidden_resized_and_reordered_columns_and_recalls_them_in_another_folder` |
| DX-115 | Designate a source volume for transfer only | `workspace_imports_from_a_transfer_only_folder_and_reopens_with_the_folder_unavailable` |
| DX-116 | Choose which compatible directory tree to copy a catalog's assets into | `workspace_collects_same_named_catalog_assets_and_reopens_the_moved_portable_catalog` |
| DX-117 | Display two independent timecode rates for the same timeline position | `both_timecodes_resolve_the_same_sample_with_a_nonzero_project_origin` · `big_counter_shows_aligned_24_and_drop_frame_timecodes_together` |
| DX-118 | Apply a non-destructive audio pull factor while working against picture | `audio_pull_moves_the_pcm_cue_against_fixed_picture_until_cleared` |
| DX-119 | Apply a video pull factor independently of audio | `picture_pull_uses_exact_clock_ratios_at_the_trimmed_source_anchor` · `picture_pull_shifts_the_decoded_frame_without_moving_the_audio_cue` |
| DX-120 | Spot to a saved user timestamp instead of the source time | `spot_uses_a_reopened_user_time_stamp_without_changing_the_original_stamp` |
| DX-121 | Continue briefly through loss of incoming timecode | `midi_timecode_freewheels_through_a_short_gap_and_follows_its_loss_policy` |
| DX-122 | Rebase external timecode to account for a known positional offset | `external_timecode_offset_rebases_the_same_incoming_frame_in_both_directions` |
| DX-123 | Feed timeline playback picture to a selected external software monitor | `external_picture_output_negotiates_ordered_frames_changes_color_and_recovers_from_disconnect` |
| DX-124 | Configure the picture viewer for a specified display color space | `video_viewer_encodes_a_generated_color_chart_in_srgb_and_display_p3` |
| DX-125 | Display selected tracks together as aligned staves | `two_selected_score_parts_share_bar_positions_and_hide_without_muting` |
| DX-126 | Choose a written clef per track | `score_exports_independent_written_clefs_after_reopening` · `score_paints_each_parts_chosen_clef_without_transposing_notes` |
| DX-127 | Display a transposing part in its written key | `export_writes_a_b_flat_parts_transposition_without_changing_playback_notes` · `score_writes_a_b_flat_part_in_c_and_enters_the_sounding_pitch` |
| DX-128 | Quantize notation display without moving MIDI events | `score_exports_only_the_chosen_parts_saved_display_quantization` · `score_display_grid_moves_only_the_chosen_parts_written_note` |
| DX-129 | Insert a MIDI note directly from the staff | `pencil_inserts_an_eighth_note_in_the_second_measure_and_undo_removes_it` |
| DX-130 | Move an existing note in time directly on the staff | `moving_a_score_note_across_its_neighbor_preserves_its_duration_and_undo` |
| DX-131 | Spell written accidentals according to key changes | `spelling_preserves_register_across_enharmonic_octave_boundaries` · `the_score_spells_one_pitch_differently_across_key_changes` |
| DX-132 | Annotate a score with a chord symbol and optional fingering diagram | `chord_annotation_edits_and_reopens_without_touching_notes` |
| DX-133 | Give piano-roll keys custom names per track | `piano_roll_key_names_are_independent_per_track_and_survive_session_reopen` |
| DX-134 | Edit notes from multiple tracks in one piano roll | `moving_notes_in_one_or_more_parts_uses_each_notes_clip_identity` |
| DX-135 | Mute an individual MIDI note without deleting it | `piano_roll_mutes_one_note_and_unmute_restores_the_original_audio` |
| DX-136 | Draw and reshape MIDI CC events in a controller lane | `piano_roll_draws_then_moves_cc1_points_without_touching_notes_or_other_controllers` |
| DX-137 | Filter the event list by MIDI event type | `midi_event_list_shows_only_cc_then_restores_notes_without_changing_playback` |
| DX-138 | Edit typed onset, pitch and duration from an event list row | `event_list_types_three_note_values_in_one_edit_and_keeps_row_identity_when_sorted` |
| DX-139 | Quantize MIDI to a reusable groove extracted from a performance | `saved_performance_offsets_apply_to_selected_notes_after_document_reload` · `groove_quantize_reuses_the_selected_performances_timing_on_selected_notes` |
| DX-140 | Choose which existing controls a mix group links | `group_links_only_the_named_mix_controls` · `group_dialog_can_create_a_volume_only_mix_group` |
| DX-141 | Link pan across a mix group | `grouped_panners_link_matching_channels_then_become_independent` |
| DX-142 | Recall a saved mix-group attribute preset | `saved_mix_link_preset_restarts_and_applies_to_different_members` |
| DX-143 | Duplicate a track group without rebuilding its membership | `duplicate_group_preserves_inactive_state_and_custom_attributes_independently` · `duplicate_group_menu_makes_a_distinct_inactive_group` |
| DX-144 | Adjust one group member temporarily without disabling its group | `shift_drag_moves_one_grouped_fader_and_the_next_gesture_relinks_it` |
| DX-145 | Choose whether grouped pan preserves member offsets | `grouped_pan_can_preserve_offsets_or_align_values` · `absolute_pan_linking_preference_applies_to_merged_panner_gestures` |
| DX-146 | Prevent automation writing on one track while it continues reading | `automation_safe_write_track_reads_its_volume_until_global_suspension` · `automation_safe_track_keeps_playing_its_lane_while_another_track_writes` · `releasing_automation_safe_does_not_bridge_across_the_protected_interval` · `automation_track_safe_persists_independently_of_mode_and_explicit_lane_edits` |
| DX-147 | Keep a relative volume trim pass separate from existing fader automation | `trim_fader_records_a_separate_relative_curve_over_playing_volume` |
| DX-148 | Extend a captured control value up to the next existing breakpoint | `captured_values_stop_at_each_lanes_own_next_breakpoint` · `captured_write_without_a_later_breakpoint_is_a_noop` · `automation_window_writes_capture_to_next_from_an_insertion` |
| DX-149 | Show the effective composite of main and trim automation before coalescing | `volume_composite_view_exposes_three_read_only_levels` · `volume_composite_matches_render_across_separate_breakpoints_and_the_fader_limit` |
| DX-150 | Automatically thin data after a recording pass | `automation_thins_only_written_data_within_tolerance_and_one_undo` |
| DX-151 | Constrain a breakpoint to the preceding or following automation value | `constrained_breakpoints_copy_the_requested_neighbors_and_undo_individually` |
| DX-152 | Resume writing from the prior punch point on a resumed latch pass | `resume_last_latch_rejoins_the_saved_punch_without_changing_preroll_pcm` |
| DX-153 | Keep a member's effective automation when removing its VCA assignment | `removing_one_vca_member_can_preserve_its_rendered_level_and_mute` |
| DX-154 | Show only whole files or only edited subclips in the clip list | `clip_list_category_filters_compose_with_the_name_query` |
| DX-155 | Sort the clip list by an editable metadata column | `clip_list_sorts_by_start_and_name_with_stable_ties_and_selection` |
| DX-156 | Inspect an audio clip's file properties from the clip list | `probing_audio_source_reports_original_rate_and_length_after_import_and_trim` · `clip_list_source_properties_keep_original_file_values_separate_from_the_clip_range` |
| DX-157 | Reveal a clip's source parent folder in the workspace | `reveal_from_clip_list_selects_saved_source_and_reports_missing_path` |
| DX-158 | Audition an isolated channel of a multichannel source from the clip list | `source_audition_isolates_channels_and_keeps_transport_still` · `clip_list_auditions_only_the_chosen_source_channel_without_changing_the_arrangement` |
| DX-159 | Record different tracks to explicitly allocated storage folders | `tracks_capture_to_allocated_folders_and_reopen_with_their_takes_and_settings` |
| DX-160 | Recover a recording allocation whose volume is unavailable | `a_missing_prepared_folder_rolls_back_other_takes_without_recreating_it` · `an_unavailable_allocation_records_only_after_confirming_a_replacement` |
| DX-161 | Estimate available recording time for each target volume | `recording_time_groups_allocated_tracks_by_volume_and_uses_capture_width` · `recording_time_probes_the_native_volume_without_creating_take_folders` · `disk_usage_shows_each_volume_duration_with_its_track_count` |
| DX-162 | Route an in-line insert through external audio hardware | `hardware_insert_round_trip_reaches_the_next_insert_and_reopens_with_the_same_ports` · `hardware_insert_slot_reports_saved_ports_latency_and_availability` |
| DX-163 | Set latency compensation per hardware insert path | `hardware_insert_round_trip_compensates_two_independent_physical_paths` |
| DX-164 | Offload processing on an armed track to a supported low-latency DSP backend | `tracking_dsp_switches_armed_inserts_restores_host_state_and_keeps_the_wet_return` · `tracking_dsp_controls_report_an_unavailable_backend_and_save_the_host_pin` |
| DX-165 | Keep an auxiliary return on the host while another path uses dedicated DSP | `tracking_dsp_switches_armed_inserts_restores_host_state_and_keeps_the_wet_return` · `tracking_dsp_controls_report_an_unavailable_backend_and_save_the_host_pin` |
| DX-166 | Release an inactive insert's processing resources while preserving its configuration | `deactivated_insert_retires_live_and_waiting_processors_and_reuses_saved_settings_on_reactivation` · `the_insert_menu_deactivates_and_restores_the_same_configured_slot` |
| DX-167 | Run independent mono plugin instances on separate channels of a multichannel strip | `split_mono_gain_processes_stereo_channels_independently_and_survives_session_reopen` · `built_in_effect_editor_switches_to_independent_mono_channels` |
| DX-168 | Widen a mono path with a mono-to-stereo insert | `mono_to_stereo_auto_pan_widens_at_its_slot_and_feeds_both_outputs_to_the_next_insert` |
| DX-169 | Run a real-time MIDI processor before an instrument | `midi_transposer_matches_pcm_of_explicitly_shifted_clip_notes_and_live_releases` · `instrument_menu_adds_and_bypasses_the_midi_transposer_in_playback` |
| DX-170 | Mark favorite plugins for quick insertion | `plugin_favorites_survive_session_replacement_and_preference_reload` |
| DX-171 | Choose a user preset as the default for new insert instances | `a_user_preset_is_the_starting_point_for_new_instances_until_restored_to_factory` |
| DX-172 | Save and load portable session-local plugin presets | `session_presets_travel_with_a_project_copy_and_stay_out_of_other_projects` |
| DX-173 | Audition a sequence of plugin presets on a timer | `timed_preset_browser_previews_real_pcm_and_commits_only_the_chosen_preset` |
| DX-174 | Open a shared project and keep an offline cache | `shared_project_dialog_reopens_the_synchronized_media_after_disconnection` |
| DX-175 | Invite a collaborator with project-specific access | `collaboration_invitations_are_single_use_recipient_bound_and_project_scoped` |
| DX-176 | Revoke an outstanding invitation | `collaboration_revocation_removal_and_leaving_preserve_other_members_access` |
| DX-177 | Remove a participant from an existing shared project | `collaboration_revocation_removal_and_leaving_preserve_other_members_access` |
| DX-178 | Inspect the transaction history of a shared project | `collaboration_conductor_history_orders_two_authors_and_keeps_failed_attempts` |
| DX-179 | Send a project-scoped message | `collaboration_messages_survive_reconnect_and_stay_inside_their_project` |
| DX-180 | Share a single track without sharing every track | `collaboration_shares_only_the_selected_track_and_its_referenced_audio_frames` |
| DX-181 | Publish revisions to an already-shared track | `collaboration_publishes_and_selectively_applies_track_updates_without_resending_audio` |
| DX-182 | Review and apply incoming track revisions selectively | `collaboration_publishes_and_selectively_applies_track_updates_without_resending_audio` |
| DX-183 | Request and transfer edit ownership of a shared track | `collaboration_transfers_track_ownership_and_preserves_both_conflict_choices` |
| DX-184 | Resolve divergent edits instead of silently replacing a shared track | `collaboration_transfers_track_ownership_and_preserves_both_conflict_choices` · `collaboration_track_panel_reviews_conflicting_positions_and_keeps_the_local_comparison` |
| DX-185 | Publish conductor-ruler changes independently of audio tracks | `collaboration_conductor_history_orders_two_authors_and_keeps_failed_attempts` |
| DX-186 | Create and reopen a standalone scene-based sketch | `a_sketch_is_created_clipped_saved_and_reopened_from_its_own_file` |
| DX-187 | Launch one clip cell at a musical boundary | `launching_a_cell_from_the_sketch_window_quantizes_and_keeps_the_edit_timeline_untouched` |
| DX-188 | Launch a row of clip cells together as a scene | `launching_a_scene_starts_two_populated_cells_together_and_skips_the_empty_track` |
| DX-189 | Record a new clip into a chosen sketch cell | `recording_generated_input_into_an_empty_cell_is_stopped_then_relaunched` |
| DX-190 | Arrange existing sketch scenes into a persistent playback sequence | `arranging_and_repeating_scenes_survives_reopen_and_plays_the_saved_order` |
| DX-191 | Place a sketch clip at a chosen edit timeline location | `placing_a_cell_at_a_nonzero_cursor_makes_a_normal_clip_and_leaves_the_cell_playable` |
| DX-192 | Save and recall complete bounce settings | `a_named_bounce_preset_recalls_the_delivery_settings_without_changing_the_filename` · `a_saved_bounce_preset_applies_to_a_new_destination_after_reopening_the_project` |
| DX-193 | Select a non-main source in the desktop bounce dialog | `choosing_a_bus_in_the_bounce_dialog_excludes_the_main_only_signal` |
| DX-194 | Bounce several independently named mix sources in one job | `named_bounce_sources_report_isolated_files_and_clean_up_only_the_failed_output` · `the_bounce_dialog_delivers_two_chosen_sources_with_independent_names` |
| DX-195 | Choose the output sample rate at bounce time | `bounce_dialog_writes_audio_at_the_selected_output_rate` · `bounce_changes_delivery_rate_without_changing_duration_pitch_or_timecode` |
| DX-196 | Deliver split mono channel files from a multichannel mix | `split_mono_bounce_writes_isolated_left_and_right_files` |
| DX-197 | Pad a selected bounce range to picture-frame boundaries | `bounce_frame_padding_preserves_an_exact_exclusive_end_at_fractional_rates` · `bounce_dialog_pads_to_picture_frames_without_changing_the_selection` |
| DX-198 | Import a bounce back into the project after successful delivery | `a_successful_bounce_imports_the_delivery_at_its_original_start` · `a_failed_bounce_publication_does_not_import_a_clip` · `a_bounce_import_never_crosses_documents_while_queued_or_decoding` |
| DX-199 | Bounce through a real-time execution mode | `desktop_realtime_bounce_is_paced_and_prints_the_playback_only_plugin_in_every_block` · `realtime_bounce_clocks_padded_audio_before_publication_and_validates_pass_options` |
| DX-200 | Open a native Pro Tools session with editable tracks | `native_ptx_opens_with_editable_tracks_media_and_mixer_and_exports_a_linked_copy` |
| DX-203 | Give an integrated audio editor random access to clip source and placement | `native_clip_editor_follows_trim_without_mutating_media_and_relinks_on_open` · `native_ara_document_reads_immutable_samples_and_relinks_its_archive` |
| DX-204 | Retain integrated audio editor state across session reopen | `native_clip_editor_follows_trim_without_mutating_media_and_relinks_on_open` |
| DX-205 | Save a named shared-project version and restore it later | `named_shared_versions_preserve_both_snapshots_and_restore_as_a_new_working_copy` |
| DX-206 | Import selected content from another project version without restoring that version | `shared_version_import_copies_only_checked_tracks_without_restoring_the_donor` |
| DX-207 | Save a local session as a synchronized project and export it back to an independent local copy | `local_session_becomes_a_shared_project_and_exports_an_independent_offline_copy` |
| DX-208 | Bypass clip gain temporarily and restore the saved gain | `gain_bypass_keeps_saved_gain_and_fades_through_reopen_and_split` |
| DX-209 | Clear only the portion of clip gain inside a time selection | `clear_clip_gain_only_flattens_the_intersecting_audio_samples` · `separating_through_a_crossfade_keeps_both_sources_and_the_summed_transition` |
| DX-210 | Nudge selected clip gain breakpoints by the time increment | `nudge_in_clip_gain_view_moves_the_selected_breakpoints_without_moving_the_clip` |
| DX-211 | Paste a clip gain pattern at corresponding beat positions in another tempo | `copied_clip_gain_uses_musical_subdivisions_on_tick_tracks_and_samples_on_linear_tracks` |
| DX-212 | Hear audio while scrubbing forwards and backwards | `scrub_output_reverses_two_generated_transients_without_starting_transport` · `scrubber_drag_tracks_both_directions_and_releases_while_stopped` |
| DX-213 | Repair an isolated waveform sample from a zoomed-in timeline | `a_sample_repair_changes_only_its_frame_and_undo_restores_the_source` · `a_clip_repair_replaces_only_its_sample_in_the_rendered_audio` · `sample_zoom_pencil_repairs_the_clicked_source_sample` |
| DX-214 | Separate and drag an interior clip selection in one gesture | `a_grabber_drag_of_an_interior_selection_separates_and_moves_it_in_one_gesture` |
| DX-215 | Trim the two boundaries of an overlap together | `overlap_trim_moves_both_edges_and_keeps_the_overlap_relation` · `a_trim_grab_on_an_overlap_moves_both_boundaries_and_restores_them_together` |
| DX-216 | Audition a proposed fade before committing it | `fades_dialog_auditions_the_proposed_curve_and_cancels_remaining_audio` |
| DX-217 | Apply automatic boundary fades without writing clip edits | `automatic_clip_fades_match_playback_and_bounce_without_editing_clip_fades_or_media` |
| DX-218 | Shift a crossfade within its available source handles | `keypad_nudge_shifts_only_the_selected_crossfade_and_stops_at_the_source_edge` |
| DX-219 | Link crossfade curves using a selected gain relationship | `adjusting_a_linked_curve_recalculates_the_opposite_gain_until_the_pair_is_unlinked` |
| DX-220 | Enable elastic timing by default only for newly created audio tracks | `the_new_track_command_applies_elastic_to_audio_rows_and_reopens` · `elastic_preference_applies_to_new_audio_from_the_track_dialog_only` |
| DX-221 | Inspect detected audio events on an editable analysis lane | `detected_elastic_events_follow_source_onsets_and_remain_editable_without_retiming` · `the_elastic_analysis_lane_shows_and_removes_detected_events` |
| DX-222 | Display the estimated original tempo of a rhythmic audio source | `estimates_two_original_click_tempos_and_rejects_a_steady_tone` · `elastic_properties_displays_source_tempo_without_warping_the_clip` |
| DX-223 | Filter detected warp candidates by event confidence | `confidence_hides_weak_onsets_without_discarding_manual_markers_or_changing_audio` · `the_analysis_context_menu_applies_a_confidence_threshold` |
| DX-224 | Add a missing analysis marker without creating a warp anchor | `manually_added_analysis_marker_reopens_without_becoming_a_warp_anchor` |
| DX-225 | Reposition an analysis marker to the correct source transient | `moving_one_analysis_event_preserves_neighbor_positions_and_rolls_back_a_collision` · `dragging_an_analysis_event_changes_one_source_position_and_undo_restores_it` |
| DX-226 | Promote an analysis marker to an editable warp anchor | `promoting_one_source_event_keeps_analysis_markers_separate_when_the_anchor_is_warped` · `an_analysis_event_can_be_promoted_and_dragged_as_a_warp_anchor` |
| DX-227 | Suppress a false transient from the source analysis | `false_transient_stays_suppressed_after_reopen_and_reanalysis` |
| DX-228 | Warp an interior event while keeping surrounding anchors fixed | `interior_warp_moves_the_selected_transient_between_fixed_pcm_boundaries` · `dragging_an_interior_warp_anchor_keeps_the_surrounding_anchors_fixed` |
| DX-229 | Warp a selected time range with shared boundaries | `selected_range_warp_pins_its_implicit_boundaries_and_preserves_pcm_outside` · `alt_dragging_an_event_warps_only_the_selected_time_range` |
| DX-230 | Apply the same time adjustment across grouped audio tracks | `exterior_warp_dialog_moves_a_linked_drum_event_and_undo_restores_both_tracks` |
| DX-231 | Follow tempo changes using a source-to-musical warp map | `a_tempo_following_warp_renders_source_beats_across_an_internal_conductor_change` · `elastic_properties_can_follow_a_tempo_change_entered_in_the_conductor_dialog` |
| DX-232 | Change an elastic clip's declared source tempo | `source_tempo_correction_conforms_to_beats_and_preserves_original_pcm` · `elastic_properties_saves_a_tempo_separately_from_matching_the_session` |
| DX-233 | Set a musical source meter for a warped clip | `seven_eighth_source_meter_groups_real_onsets_and_keeps_project_meter` · `elastic_properties_declares_a_seven_pulse_source_bar_and_uses_its_estimate` |
| DX-234 | Choose real-time or pre-rendered processing per elastic track | `realtime_and_rendered_elastic_keep_pitch_and_duration_and_only_print_when_rendered` · `a_warped_realtime_clip_materializes_the_same_audio_when_switching_modes` · `the_elastic_track_menu_switches_between_realtime_and_rendered_sources` |
| DX-235 | Disable elastic processing and explicitly keep or revert the result | `disable_keep_and_revert_preserve_the_selected_audio_through_reopen` · `revert_collision_keeps_every_target_track_and_clip_unchanged` · `disable_choices_dispatch_distinct_actions_and_cancel_dispatches_nothing` |
| DX-236 | Rename an assigned path from a track routing selector | `routing_selector_renames_the_shared_bus_without_changing_assignments_or_pcm` |
| DX-237 | Temporarily disable one track's route while retaining its assignment | `disabling_one_input_assignment_preserves_the_shared_bus_and_reopens_inactive` · `deactivated_hardware_input_silences_monitoring_while_clip_playback_still_works` |
| DX-238 | Pin all members of a group as one operation | `pinning_a_group_keeps_member_lanes_visible_and_one_undo_restores_mixed_pins` |
| DX-239 | Resize the pinned track area independently of normal track scroll | `pinned_area_preference_fits_or_holds_size_without_moving_ordinary_scroll` |
| DX-240 | Set tempo by tapping an input rhythm | `the_toolbar_tap_button_measures_a_repeated_rhythm_at_the_playhead` |
| DX-241 | Draw a continuous tempo gesture in the graph | `a_pencil_curve_and_its_midpoint_remain_a_preview_until_the_handle_is_released` |
| DX-242 | Choose sampling density for drawn tempo events | `drawn_tempo_density_changes_spacing_and_keeps_end_rate_and_exterior_intact` |
| DX-243 | Drag an existing tempo point to a new location and value | `dragging_one_point_moves_its_tick_and_bpm_as_one_undoable_edit` |
| DX-244 | Copy a selected group of tempo changes to another musical position | `copied_tempo_changes_paste_at_relative_beats_and_preserve_source_and_beat_units` · `focused_tempo_graph_copies_and_pastes_at_the_edit_cursor` |
| DX-245 | Anchor a user-selected bar and beat to a specific audio sample | `two_generated_transients_stay_bound_to_their_beats_after_bundle_reopen` |
| DX-246 | Adjust a beat anchor visually while retaining neighboring anchors | `dragging_a_beat_anchor_snaps_to_the_grid_and_preserves_its_neighbors` |
| DX-247 | Create historical session checkpoints on a configurable schedule | `scheduled_checkpoints_keep_dirty_history_and_stop_when_disabled` |
| DX-248 | Configure retention for historical session backups | `numbered_session_backups_keep_the_configured_latest_versions` |
| DX-249 | Open a historical backup with the original media links intact | `opening_a_numbered_backup_reuses_original_audio_without_touching_the_project` |
| DX-250 | Open a session with plugin instances disabled for troubleshooting | `safe_mode_open_disables_plugin_instances_and_normal_open_restores_them` |
| DX-251 | Assign an unused playlist to a different compatible track | `assigning_an_inactive_playlist_preserves_the_take_and_repairs_indices` · `the_playlist_selector_assigns_an_inactive_take_to_a_compatible_track` |
| DX-252 | Keep a deleted track's playlists available for reassignment | `a_deleted_tracks_playlists_survive_reopen_and_reassign_to_another_track` |
| DX-253 | Rename one alternate take without changing the active playlist | `managing_alternate_playlists_preserves_the_active_take_and_designations_after_reopen` |
| DX-254 | Delete selected inactive playlists without removing every alternate | `managing_alternate_playlists_preserves_the_active_take_and_designations_after_reopen` |
| DX-255 | Reorder alternate take lanes while keeping active content intact | `managing_alternate_playlists_preserves_the_active_take_and_designations_after_reopen` |
| DX-256 | Resize one alternate playlist lane | `resizing_one_alternate_lane_preserves_main_clip_hit_targets_and_neighbor_height` |
| DX-257 | Keep take generations synchronized across tracks added to a group | `grouped_playlist_takes_keep_their_generation_when_a_track_joins_late` |
| DX-258 | Find a matching alternate take for a clip by position and rating | `matching_alternate_takes_rank_eligible_clips_and_replace_only_the_nominated_edit` |
| DX-259 | Audition just the lead-in or tail of a selection | `auditioning_either_selection_margin_plays_only_its_configured_pcm_and_preserves_ranges` |
| DX-260 | Audition either edge of a selection independently | `auditioning_inside_either_selection_edge_skips_the_interior_and_keeps_the_edit_range` |
| DX-261 | Fade the monitor signal in at transport start | `transport_start_fade_ramps_the_monitor_and_leaves_the_offline_bounce_unchanged` |
| DX-262 | Prime playback so media is prepared before pressing Play | `priming_prepares_playback_without_rolling_and_play_reuses_the_snapshot` |
| DX-263 | Follow an authorized local music peer’s beat phase and tempo | `pure_data_peer_changes_tempo_and_soundcraft_audio_keeps_the_same_beat_phase` · `tempo_packets_require_pairing_finite_values_and_a_valid_transport_state` |
| DX-264 | Hear a configurable count-in before recording begins | `two_bar_count_in_clicks_first_and_keeps_the_count_out_of_the_take` |
| DX-265 | Prepare armed tracks for recording without starting transport | `preparing_a_recording_parks_the_takes_until_record_starts_the_pass` |
| DX-266 | Cancel an active take without placing it in the edit | `canceling_a_take_leaves_the_edit_and_undo_history_untouched` |
| DX-267 | Protect an individual track from accidental record arming | `record_safe_protects_direct_and_group_arming_while_the_other_track_records_pcm` |
| DX-268 | Use independent monitoring levels for playback and recording | `playback_and_record_monitor_levels_change_the_monitor_without_touching_the_input` · `independent_monitor_levels_leave_callback_captured_pcm_unchanged` |
| DX-269 | Recall linked monitoring levels when requested | `linked_monitor_levels_follow_each_other_until_unlinked` · `monitor_link_control_reads_and_writes_the_saved_link` |
| DX-270 | Capture material immediately before a playback punch so the edit can be extended | `a_captured_punch_take_keeps_pre_punch_material_for_an_earlier_extension` |
| DX-271 | Overwrite a prepared recording file in place in an explicit destructive mode | `destructive_overwrite_replaces_only_the_clip_samples_and_requires_confirmation` |
| DX-272 | Capture an unrecorded performance retrospectively from live MIDI | `retrospective_capture_places_recent_live_notes_with_performance_timing` |
| DX-273 | Record supported incoming system-exclusive MIDI packets into a clip | `sysex_packets_are_recorded_with_their_timestamp_and_survive_reopen` · `a_complete_sysex_packet_is_queued_and_a_truncated_one_is_ignored` |
| DX-274 | Write played MIDI notes into step input from a connected keyboard | `stopped_hardware_step_input_commits_a_chord_once_then_advances_for_the_next_note` |
| DX-275 | Follow selection for live monitoring on an instrument track | `the_instrument_monitoring_menu_saves_the_follow_selection_choice` · `stopped_midi_monitoring_can_follow_unarmed_instrument_selection` |
| DX-276 | Solo through an after-fader listen path without muting the main mix | `afl_follows_the_soloed_fader_while_main_mix_and_sip_keep_their_own_routing` |
| DX-277 | Solo through a pre-fader listen path | `pfl_monitors_the_processed_pre_fader_signal_while_main_and_afl_follow_the_fader` |
| DX-278 | Select a center attenuation law for stereo panning | `session_pan_depth_changes_center_gain_and_preserves_hard_panned_level` · `session_setup_can_change_the_stereo_pan_depth` |
| DX-279 | Create a receiving track directly from a send | `creating_a_send_return_connects_and_preserves_the_source_send_in_one_undo` · `the_send_chooser_creates_a_named_aux_return_and_opens_the_new_send` |
| DX-280 | Route a send to an existing track directly from the chooser | `a_send_can_target_an_existing_aux_without_changing_other_inputs` · `the_send_chooser_can_pick_an_existing_aux_by_track_name` |
| DX-281 | Deactivate a send while keeping its target and settings | `an_inactive_send_stops_feeding_its_bus_and_reactivates_with_all_settings` · `the_send_menu_toggles_activity_without_removing_the_assignment` |
| DX-282 | Open simultaneous independent send control windows | `two_send_windows_keep_fader_changes_on_their_own_slots` |
| DX-283 | Read individual send levels in the assignment view | `assignment_meters_show_each_live_send_and_independent_mutes_on_a_shared_bus` |
| DX-284 | Draw and display an independent timeline range from the ruler | `an_unlinked_ruler_range_can_be_drawn_and_slid_two_seconds_without_moving_the_edit` |
| DX-285 | Copy one endpoint between timeline and edit ranges | `copying_an_endpoint_between_unlinked_ranges_leaves_the_other_three_fixed` |
| DX-286 | Nudge only the start or end of an edit range | `nudging_an_edit_endpoint_moves_one_frame_and_stops_at_the_other_endpoint` |
| DX-287 | Type exact start, end and length in edit toolbar fields | `selection_counters_edit_start_end_and_length_and_discard_an_uncommitted_draft` |
| DX-288 | Follow track selection while vertical Zoom Toggle is active | `zoom_toggle_follows_audio_and_midi_selection_only_when_enabled` · `zoom_toggle_scrolls_a_newly_fitted_track_into_view` |
| DX-289 | Navigate vertically from the session overview | `clicking_a_lower_overview_row_scrolls_the_tracks_without_panning_time` |
| DX-290 | Name alternate marker rulers independently | `two_alternate_marker_rulers_keep_their_names_and_membership_after_reopening` |
| DX-291 | Copy and paste marker ranges between selected rulers | `marker_ruler_copy_and_paste_transfers_only_that_rulers_markers_and_keeps_clipboard_audio` |
| DX-292 | Filter memory locations by search text and type | `memory_location_filters_combine_comments_and_type_without_editing_the_session` |
| DX-293 | Recall a stored zoom layout without moving the edit range | `a_reopened_view_only_location_recalls_zoom_and_heights_without_moving_either_range` |
| DX-294 | Choose musical or absolute reference independently for each marker | `only_musically_referenced_markers_follow_tempo_after_reopening` |
| DX-295 | Attach a marker to an individual track | `same_time_track_markers_keep_their_names_owners_and_separate_visibility_after_reopening` |
| DX-296 | Commit a track while preserving separable clip boundaries | `commit_as_separate_clips_keeps_the_original_gap_and_audible_delay_tails` |
| DX-297 | Commit only the selected time range | `commit_selection_preserves_its_project_position_and_wet_preceding_context` |
| DX-298 | Choose what happens to the source track after a commit | `commit_source_disposition_preserves_requested_visibility_and_identical_generated_pcm` |
| DX-299 | Commit the insert chain only through a chosen slot | `commit_through_insert_bakes_only_the_prefix_with_live_suffix_at_its_original_slot` |
| DX-300 | Drag a MIDI clip to audio as a rendered edit | `render_midi_clip_isolates_one_instrument_region_and_keeps_the_notes_editable` · `alt_drag_prints_one_midi_clip_onto_an_audio_lane_and_keeps_the_source` |
| DX-301 | Choose the precision used for track-render files | `track_commit_writes_chosen_pcm_precision_and_preserves_float_headroom_after_reopen` · `track_commit_precision_menu_writes_the_requested_file_header` |
| DX-302 | Freeze a track to cache its processed audio and release insert work | `full_freeze_replaces_insert_work_and_reopens_with_the_same_signal` · `instrument_freeze_keeps_midi_and_insert_automation` |
| DX-303 | Freeze through a selected insert and keep later effects live | `freeze_through_first_insert_keeps_later_insert_live_and_preserves_its_edits` · `a_filled_insert_menu_freezes_through_that_slot_and_keeps_the_next_insert_editable` |
| DX-304 | Block edits that would invalidate a freeze until it is safely released | `frozen_cache_rejects_baked_edits_but_allows_live_faders_later_inserts_and_unrelated_clips` |
| DX-305 | Export a track bounce as a file without adding a committed track | `track_bounce_writes_only_the_frozen_track_and_leaves_project_and_linked_media_untouched` · `track_menu_bounce_browses_and_exports_without_committing_a_track` |
| DX-306 | Export clips to a chosen supported file format | `the_clip_export_dialog_delivers_selected_mono_and_stereo_clips_as_flac` |
| DX-307 | Control sample-rate conversion for exported clips | `the_clip_export_dialog_converts_to_44100_without_changing_duration_pitch_or_source` |
| DX-308 | Capture a named subclip without altering the current timeline clip | `capture_dialog_keeps_the_original_clip_and_places_the_saved_middle_range` |
| DX-309 | Discard historical undo and redo actions explicitly | `clearing_history_requires_confirmation_and_preserves_the_current_document` |
| DX-310 | Jump to a chosen redoable state in the history panel | `choosing_a_later_redo_row_reapplies_edits_through_that_state` |
| DX-311 | Zoom continuously around a chosen origin using a drag gesture | `shift_drag_zooms_continuously_around_the_origin_or_changes_only_the_waveform_scale` |
| DX-312 | Return automatically to the previous edit tool after a single zoom | `one_shot_zoom_fits_the_range_and_the_next_drag_trims_the_clip` |
| DX-313 | Extend a clip edge by nudging the trim rather than moving the whole clip | `nudge_clip_edges_uses_the_nudge_value_and_preserves_the_other_edge_and_pcm` · `nudge_clip_edge_respects_stretched_media_neighbors_and_locked_clips` |
| DX-314 | Compact project audio by keeping only used source ranges and handles | `compact_session_copy_reopens_disjoint_audio_with_handles_and_the_same_mix` · `a_keyboard_selected_compact_copy_uses_the_entered_trim_handles` |
| DX-315 | Recall the display settings for one window without changing other layouts | `a_mix_only_configuration_recalls_its_controls_without_replacing_the_edit_layout` |
| DX-316 | Undo and redo a layout recall independently of project edits | `undo_and_redo_of_layout_recall_never_consume_edit_history` |
| DX-317 | Update the configuration currently recalled | `manual_and_automatic_updates_save_only_the_recalled_configuration` |
| DX-318 | Import a named display configuration from another session | `a_named_donor_configuration_imports_and_recalls_without_changing_the_recipient_project` |
| DX-319 | Tile regular windows horizontally or vertically independently of tool windows | `regular_viewports_follow_the_tiling_axis_with_room_for_both_window_frames` · Native X11 bounds and Transport visibility |
| DX-320 | Close only the foreground tool window | `closing_the_foreground_output_tool_preserves_its_sibling_and_settings` |
| DX-321 | Show tracks that contain clips intersecting the timeline selection | `showing_tracks_in_selection_filters_active_clips_without_changing_playback` · `tracks_list_visibility_menu_uses_the_time_selection` |
| DX-322 | Sort tracks by name or type from the track list | `sorting_tracks_moves_subtrees_and_preserves_routes_and_selection` · `tracks_list_options_sort_by_name_and_type` |
| DX-323 | Choose whether hidden tracks consume displayed track numbers | `track_number_preference_counts_only_shown_tracks_when_cleared` |
| DX-324 | Collapse folder descendants directly in the track list | `closing_a_folder_in_the_track_list_preserves_nested_disclosure_and_hidden_tracks` |
| DX-325 | Organize tracks using a basic folder that preserves their routing | `a_basic_folder_preserves_the_members_routes_and_mix_through_collapse` |
| DX-326 | Choose whether to keep or remove a folder's tracks when deleting it | `deleting_folder_members_removes_each_descendant_once_and_keeps_siblings` · `folder_delete_menu_can_keep_members_delete_the_subtree_or_cancel` |
| DX-327 | Display when each undoable edit was created | `undo_and_redo_preserve_original_history_times` · `showing_history_timestamps_changes_only_the_panel_preference` |
| DX-328 | Choose sample-rate conversion quality when importing audio | `audio_import_resampling_modes_preserve_duration_and_reject_out_of_band_audio` |
| DX-329 | Align the tail of an imported audio file with the edit cursor | `desktop_audio_drop_aligns_the_clip_tail_to_the_edit_cursor` |
| DX-330 | Adopt an imported loop's declared tempo when starting a session | `audio_import_adopts_declared_loop_tempo_only_when_chosen_for_an_empty_session` |
| DX-331 | Conform a tempo-tagged loop to the session while importing | `audio_import_conforms_a_tagged_two_bar_loop_and_leaves_the_one_shot_unchanged` |
| DX-332 | Import audio tracks directly from a supported CD source | `audio_cd_dialog_extracts_only_the_selected_pcm_sectors_from_a_cue_image` |
| DX-333 | Import slice boundaries from a supported REX loop | `native_rex_slices_keep_their_authored_timing_and_playback_with_fades_on_or_off` · `native_rex_dialog_applies_saved_fade_defaults_and_uses_native_tempo` |
| DX-334 | Open legacy Sound Designer II audio | `import_audio_uses_sd2_appledouble_format_and_reports_missing_resource_fork` |
| DX-335 | Export clip range definitions that reference existing media | `clip_group_dialog_can_reopen_two_ranges_that_share_an_existing_media_file` |
| DX-336 | Split a format-0 MIDI file into tracks by channel on import | `midi_import_dialog_splits_format_zero_notes_and_controllers_by_channel` |
| DX-337 | Choose dedicated MIDI tracks as the import destination | `midi_import_dialog_creates_a_plain_midi_track_without_loading_an_instrument` |
| DX-338 | Import MIDI as reusable clips without creating tracks | `midi_import_can_reopen_a_clip_list_phrase_and_place_it_at_the_destination_tempo` |
| DX-339 | Import a MIDI file's key signatures independently of its tempo map | `midi_import_dialog_maps_key_changes_at_project_tempo_when_tempo_import_is_disabled` |
| DX-340 | Import marker events from a Standard MIDI File into an unmarked session | `midi_import_dialog_keeps_named_markers_at_their_musical_positions` |
| DX-341 | Export a single MIDI stream in Standard MIDI File format 0 | `midi_export_can_deliver_a_single_stream_with_tempo_and_both_channels` |
| DX-342 | Bring selected marker rulers across in session import | `session_data_imports_only_the_chosen_marker_ruler_at_the_requested_offset` |
| DX-343 | Preserve a selected folder hierarchy when importing session tracks | `session_import_remaps_nested_folders_without_reusing_an_existing_summing_bus` |
| DX-344 | Import linked split-channel AAF sources into one coherent clip | `aaf_import_dialog_assembles_ordered_linked_mono_legs_at_the_same_clip_sample` |
| DX-345 | Export an AAF with embedded media suitable for transfer without sidecars | `aaf_export_dialog_embeds_reusable_source_audio_and_leaves_no_sidecars` |
| DX-346 | Import audio carried in MXF media | `import_audio_opens_independent_pcm_mxf_and_keeps_its_first_sample` |
| DX-347 | Export broadcast picture sound as MXF audio | `export_pcm_mxf_writes_the_selected_mix_and_declares_its_start_timecode` |
| DX-348 | Choose the main picture track without reordering tracks | `choosing_the_lower_main_picture_track_changes_the_preview_without_reordering_lanes` |
| DX-349 | Import picture without automatically creating an audio track | `video_import_dialog_uses_the_chosen_track_and_audio_setting` |
| DX-350 | Extract a movie clip's audio at its current edit position | `extracted_movie_audio_uses_the_current_picture_offset_range_and_requested_track` · `extracting_from_the_video_clip_menu_creates_audio_at_the_trimmed_edit` |
| DX-351 | Choose a destination video track during import | `video_import_dialog_uses_the_chosen_track_and_audio_setting` |
| DX-352 | Lock a video track against picture edits while permitting audio edits | `a_video_track_lock_blocks_picture_edits_but_keeps_parallel_audio_editable_after_reopen` |
| DX-353 | Switch the video lane between frame thumbnails and a simplified block view | `switching_to_video_blocks_hides_cached_thumbnails_without_changing_the_picture_edit` |
| DX-354 | Define a timeline range directly in the video overview | `dragging_across_two_video_scenes_sets_the_timeline_range_on_the_same_picture_track` |
| DX-355 | Keep the picture viewer above other app panels while editing | `keeping_video_on_top_preserves_its_layer_when_the_big_counter_gains_focus` |
| DX-356 | Carry timecode as a movie track in delivery output | `movie_delivery_uses_the_nonzero_session_timecode_and_exact_selection` · `bounce_movie_dialog_renders_the_selected_picture_with_timecode` |
| DX-357 | Select PCM or AAC audio for a movie delivery | `pcm_and_aac_deliver_the_same_picture_and_exact_audio_range` · `bounce_movie_dialog_audio_codec_choice_delivers_aac` |
| DX-358 | Analyze MIDI notes as rhythmic triggers with a chosen chord policy | `beat_analysis_chooses_the_first_or_loudest_attack_of_each_midi_chord` |
| DX-359 | Describe an analysis range using the source's meter and bar count | `beat_analysis_labels_two_bars_of_five_four_without_changing_project_meter` |
| DX-360 | Favor low or high frequency onsets when analyzing beats | `beat_analysis_frequency_emphasis_separates_bass_and_treble_attacks` |
| DX-361 | Inspect analyzed beat triggers on the timeline by rhythmic resolution | `beat_analysis_shows_the_beat_or_subdivision_trigger_set_on_the_timeline_without_creating_markers` |
| DX-362 | Correct the assigned beat of a detected trigger without moving audio | `corrected_beat_assignment_maps_the_original_hit_without_moving_the_audio_edit` |
| DX-363 | Generate a changing tempo map from approved transient positions | `approved_triggers_fit_each_tempo_interval_and_preserve_the_surrounding_map` · `corrected_beat_assignment_maps_the_original_hit_without_moving_the_audio_edit` |
| DX-364 | Keep tick-based material at absolute positions during tempo-map generation | `generating_the_approved_tempo_map_can_keep_selected_audio_and_midi_at_their_sample_positions` |
| DX-365 | Separate at a configurable distance before a detected hit | `beat_separation_places_a_twenty_millisecond_lead_in_and_keeps_the_attack_as_a_sync_point` |
| DX-366 | Save a collection of approved triggers gathered across tracks | `approved_kick_and_snare_triggers_merge_an_overhead_duplicate_and_reopen_without_analysis` |
| DX-367 | Conform audio clip timing to a rhythmic grid with adjustable strength | `audio_quantize_moves_half_the_sample_distance_and_respects_the_exclusion_window` |
| DX-368 | Align audio clip attacks to an arbitrary groove template | `a_saved_groove_moves_three_rendered_audio_attacks_without_rewriting_pcm` |
| DX-369 | Fill beat-edit gaps using source handles and optionally add pre-transition fades | `beat_gap_fill_extends_verified_handles_retains_the_attack_and_reports_an_unavailable_gap` |
| DX-370 | Assign different user samples to separate drum pads in one instrument | `separate_drum_pad_assignments_render_only_their_own_samples_after_reopen` |
| DX-371 | Select among several samples on a pad by input velocity | `pad_velocity_layer_switches_on_the_exact_boundary_after_reopen` |
| DX-372 | Layer multiple samples on one pad hit | `one_drum_hit_sums_both_sample_slots_with_their_own_gains_after_reopen` |
| DX-373 | Cycle pad samples across repeated hits | `round_robin_repeats_slot_order_and_restarts_after_mixer_reset` |
| DX-374 | Trim a pad sample's playback end independently of its loop endpoint | `one_shot_end_matches_a_physically_shorter_sample_without_changing_the_loop_markers` · `sampler_end_control_omits_the_one_shot_tail_and_keeps_its_loop_points` |
| DX-375 | Route one drum pad to an individual mixer output | `drum_pad_aux_output_routes_isolated_pcm_through_the_return_mixer` |
| DX-376 | Solo or mute a single pad inside a kit | `a_pad_solo_filters_other_notes_and_clearing_it_restores_the_previous_mutes` · `drum_pad_solo_in_the_instrument_window_preserves_existing_mute_settings` · `pad_mute_and_solo_gate_assigned_pcm_without_restarting_the_voice` |
| DX-377 | Write beat patterns in an instrument's host-synchronized step sequencer | `drum_step_pattern_uses_host_positions_across_block_sizes_stop_and_locate` |
| DX-378 | Give two drum lanes different cycle lengths | `coprime_drum_lane_cycles_realign_without_restarting_at_bars_or_tempo_changes` |
| DX-379 | Swing one drum pattern lane independently | `lane_swing_moves_only_offbeats_and_preserves_pattern_cells_and_locate_phase` |
| DX-380 | Advance or delay an entire drum lane relative to its grid | `signed_lane_offset_advances_and_delays_hits_without_reprogramming_steps` |
| DX-381 | Use an independent subdivision rate for each drum lane | `independent_lane_subdivisions_keep_eighths_and_triplets_on_host_time` |
| DX-382 | Play a drum pattern row in a specified direction | `drum_lane_direction_changes_sparse_step_order_without_repeating_endpoints` |
| DX-383 | Set the probability of individual sequencer steps | `drum_step_probability_respects_zero_certainty_and_a_repeatable_pattern_seed` |
| DX-384 | Change pitch for one drum sequencer step without retuning the pad | `sequencer_step_pitch_transposes_only_that_hit_and_keeps_the_assigned_pad` |
| DX-385 | Pan individual hits from one programmed drum pad | `sequencer_step_pan_places_individual_hits_left_center_and_right` |
| DX-386 | Export a programmed instrument pattern as MIDI | `export_pattern_midi_keeps_rows_velocities_timing_and_selected_length` |
| DX-387 | Render each instrument pattern lane as an isolated audio file | `export_pattern_lane_audio_delivers_isolated_pads_with_common_start_and_length` |
| DX-388 | Blend per-pad effect sends inside one drum instrument | `internal_delay_send_echoes_one_pad_while_the_other_remains_dry` · `drum_pad_solo_in_the_instrument_window_preserves_existing_mute_settings` |
| DX-389 | Control multiple sampler parameters with an authored macro | `sampler_macro_recalls_two_authored_ranges_and_drives_their_parameters` |
| DX-390 | Choose monophonic sample glide without retriggering overlapping notes | `sampler_legato_glides_without_restarting_the_envelope_or_sample_cursor` · `sampler_end_control_omits_the_one_shot_tail_and_keeps_its_loop_points` |
| DX-391 | Route synthesizer modulation sources to chosen destinations | `synth_matrix_recalls_independent_envelope_pitch_and_lfo_cutoff_routes` |
| DX-392 | Generate an arpeggio from held synthesizer notes | `synth_arpeggiator_follows_played_order_gate_and_release_at_host_tempo` |
| DX-393 | Set a synth modulation oscillator to musical tempo and choose note restart behavior | `synth_lfo_pitch_follows_host_subdivision_and_restarts_at_authored_note_phase` |
| DX-394 | Set a delay insert time as a musical subdivision | `mod_delay_eighth_note_repeats_track_a_host_tempo_change` · `stereo_pair_control_assigns_matching_mono_clips_and_prints_a_right_side_echo` |
| DX-395 | Balance early reflections independently of the reverb tail | `early_reflection_level_changes_only_early_reverb_and_tail_can_be_muted_independently` |
| DX-396 | Modulate reverb decay in response to input dynamics | `room_reverb_decay_dynamics_follows_threshold_and_ratio_of_original_bursts` |
| DX-397 | Shape reverb output with a post-reverb multiband EQ | `reverb_wet_eq_shapes_reflections_and_tail_without_treating_the_dry_signal` |
| DX-398 | Shift vocal formants independently of fundamental pitch | `formant_shift_moves_vowel_envelope_without_changing_fundamental_or_duration` |
| DX-399 | Read momentary, short-term and integrated loudness while mixing | `live_main_output_tracks_loudness_windows_across_a_level_change_and_reset` · `desktop_loudness_window_exposes_playing_pcm_and_reset_to_accessibility` |
| DX-400 | Inspect a rolling graph of loudness and true peak | `loudness_history_retains_only_its_latest_minute_in_sample_order` · `desktop_loudness_window_exposes_playing_pcm_and_reset_to_accessibility` |
| DX-401 | Choose between documented noise-shaping profiles in dither | `dither_profiles_keep_the_bit_depth_and_change_the_noise_spectrum` |
| DX-402 | Blend an independent noise generator into the oscillator mix | `synth_noise_level_raises_broadband_floor_and_keeps_the_pitched_oscillator` |
| DX-403 | Add an independent octave-down oscillator while retaining both main oscillators | `synth_sub_oscillator_tracks_an_octave_down_and_preserves_both_main_tones` |
| DX-404 | Stack multiple detuned saws within each played voice | `synth_saw_stack_adds_detuned_peaks_at_a_controlled_level` |
| DX-405 | Switch the synth filter between distinct response types | `synth_filter_types_keep_their_passbands_after_reopening` |
| DX-406 | Audition a MIDI note while editing it | `piano_roll_note_drag_auditions_the_edited_pitch_only_when_enabled` · `callback_releases_audition_before_retargeting_and_after_timeout` · `virtual_audition_sounds_only_on_its_target_while_transport_is_stopped` |
| DX-407 | Set an inserted note's duration independently of snap spacing | `pencil_inserts_an_eighth_note_without_changing_sixteenth_note_snap` |
| DX-408 | Draw a series of repeated MIDI notes with one gesture | `one_pencil_drag_paints_four_grid_steps_and_one_undo_removes_the_gesture` |
| DX-409 | Trim a MIDI note's onset while holding its release position | `dragging_selected_leading_edges_moves_onsets_and_keeps_releases_fixed` |
| DX-410 | Split a sustained note at an interior cursor position | `piano_roll_splits_a_sustained_note_at_the_pointer_and_undoes_both_halves` |
| DX-411 | Adjust spacing between systems in a score | `print_score_controls_staff_and_system_spacing_independently` |
| DX-412 | Apply non-destructive MIDI playback transforms to one clip | `midi_clip_real_time_properties_change_only_the_selected_clips_playback` · `changing_clip_transpose_while_a_note_sounds_releases_its_old_pitch` |
| DX-413 | Quantize note releases independently of attacks | `midi_operations_quantize_note_releases_keeps_attacks_and_positive_lengths` |
| DX-414 | Add bounded timing variation while quantizing MIDI | `midi_operations_quantize_applies_bounded_deterministic_timing_variation` |
| DX-415 | Apply a velocity ramp over selected notes | `velocity_ramp_uses_timeline_positions_across_selected_midi_parts` · `velocity_ramp_updates_only_selected_notes_and_interpolates_by_onset` |
| DX-416 | Transpose by scale degrees according to the key | `scale_degree_transpose_uses_the_key_at_each_selected_notes_attack` |
| DX-417 | Select top or bottom notes of each chord as a voice | `select_chord_voice_then_velocity_edits_only_the_chosen_extremes` |
| DX-418 | Automate a track's switch between bed and object outputs | `renderer_switch_points_send_each_sample_only_to_the_bed_or_the_object` · `renderer_switch_lane_edits_equal_times_atomically_and_preserves_unassigned_points` |
| DX-419 | Solo or mute an immersive delivery group while monitoring | `renderer_monitor_soloes_one_delivery_group_without_changing_delivery_data` · `the_renderer_delivery_group_selector_drives_the_monitor_solo` |
| DX-420 | Inspect individual renderer inputs for signal and availability | `renderer_input_status_separates_a_connected_feed_from_an_unavailable_one` · `renderer_inputs_show_a_live_level_and_a_disconnected_input_separately` |
| DX-421 | Recall renderer monitoring layouts independently of the project output | `selecting_a_renderer_monitor_layout_leaves_the_project_output_alone` · `stereo_and_multichannel_monitor_layouts_change_device_pcm_without_changing_the_project_output` |
| DX-422 | Apply a personal headphone calibration independently of project output | `headphone_calibration_button_loads_and_clears_a_local_profile_without_an_edit` · `a_loaded_headphone_calibration_changes_only_binaural_monitoring_of_an_authored_object` |
| DX-423 | Import renderer-specific metadata from another session | `renderer_metadata_import_moves_only_named_assignments_and_rejects_duplicate_objects` |
| DX-427 | Create lower-order Ambisonics subpaths within a parent path | `a_lower_order_subpath_receives_only_its_parent_coefficients` · `output_fanout_and_lower_order_subpath_are_checked_and_saved` |
| DX-428 | Chase linear timecode received on a supported audio or hardware input | `hardware_ltc_input_locks_to_adjacent_frames_and_surfaces_a_discontinuity` |
| DX-429 | Generate a linear timecode signal for a selected output | `hardware_ltc_output_encodes_located_frame_labels_and_leaves_the_project_mix_clean` |
| DX-430 | Select an external device clock and show measured lock and loss | `alsa_clock_reference_locks_to_observed_edges_and_word_output_drives_an_independent_follower` · `hardware_clock_controls_follow_actual_alsa_lock_loss_and_use_the_project_rate` |
| DX-431 | Lock picture presentation to a supported external frame reference | `picture_reference_presents_the_external_frame_and_holds_it_on_loss` |
| DX-432 | Locate an external deck from the application transport | `serial_deck_cue_requires_ack_and_reports_the_returned_position_without_recording` |
| DX-433 | Follow external deck play and stop in a remote machine role | `deck_follow_only_uses_remote_play_and_stop_while_connected` · `stale_deck_transport_actions_are_ignored_in_local_mode` |
| DX-434 | Map remote record arming to a selected deck channel profile | `deck_channel_profile_arms_only_requested_mapped_channels_and_never_records` · `the_deck_arming_panel_selects_a_named_profile_by_keyboard` |
| DX-435 | Link transport across authorized peer sessions | `linked_transport_tracks_nonzero_timecode_and_locates_then_unlinks` · `linked_transport_refuses_the_wrong_pairing_code_and_mismatched_clock` |
| DX-436 | Share the active playback selection with linked peers | `linked_transport_shares_only_the_playback_bounds_with_both_peers_opted_in` |
| DX-437 | Coordinate solo states across linked playback systems | `linked_transport_solo_matches_names_without_overwriting_the_follower_mix` |
| DX-438 | Run picture on a separate machine linked to the audio project | `linked_transport_picture_only_decodes_remote_frames_without_rolling_audio` |
| DX-439 | Append a chosen number of empty measures in the score view | `score_view_appends_empty_bars_without_moving_notes_or_tempo` |
| DX-440 | Jump directly to a numbered score page | `score_pages_jump_to_numbered_measures_and_step_with_navigation` |
| DX-441 | Fit a full score page by width or height | `score_page_fit_keeps_the_intended_dimension_inside_the_viewport` |
| DX-442 | Display swung eighths as straight notation without altering playback | `straighten_swing_control_changes_display_only` · `straighten_swung_eighths_changes_only_display_positions` |
| DX-443 | Set the written pitch boundary between grand-staff staves | `grand_staff_split_moves_the_rendered_head_between_staves_without_changing_playback` |
| DX-444 | Print a configured score through a desktop print dialog | `desktop_score_print_previews_ordered_parts_and_pages_then_prints_pdf_or_cancels` · Poppler PDF page and image checks |
| DX-445 | Open a generated score directly in a configured notation companion app | `notation_handoff_cancels_cleanly_and_launches_once_with_only_the_checked_parts` |
| DX-446 | Name a MIDI device profile and bind its hardware ports | `a_reopened_midi_studio_alias_routes_only_its_port_and_channel` |
| DX-447 | Export and restore a portable MIDI studio configuration | `midi_studio_exports_two_profiles_and_restores_their_ports_in_a_fresh_session` |
| DX-448 | Load named banks and patches from a permitted device definition | `a_reopened_midi_definition_keeps_two_distinct_named_banks_with_the_same_program` |
| DX-449 | Set the default external bank and program for a MIDI track | `saved_track_program_sends_bank_bytes_before_default_and_later_clip_program` |
| DX-450 | Monitor incoming MIDI through a fixed external target independently of track selection | `fixed_external_midi_monitor_forwards_once_without_armed_tracks_and_stops_when_disabled` |
| DX-451 | Give track and master meters independent ballistics | `peak_and_integrating_meters_respond_differently_to_a_transient_and_a_sustained_tone` |
| DX-452 | Link meter type selection across tracks and master | `linking_follows_the_track_meter_and_unlinking_allows_independent_types` · `meter_profile_preferences_apply_linked_and_independent_types` · `idle_master_meter_keeps_the_independent_master_profile` |
| DX-453 | Adjust the release time of a meter profile | `release_rate_sets_how_fast_a_peak_falls` |
| DX-454 | Set the meter's reference level for calibrated monitoring | `calibration_reference_puts_a_tone_at_the_nominal_mark` |
| DX-455 | Choose an integration time for an integrating meter | `integration_window_sets_how_quickly_a_tone_reaches_its_level` |
| DX-456 | Configure high and low meter color thresholds | `colour_breaks_change_the_zone_but_not_the_level` |
| DX-457 | Set peak-marker hold duration or disable peak hold | `peak_hold_modes_hold_for_three_seconds_indefinitely_or_not_at_all` |
| DX-458 | Configure automatic clearing of clip indications | `clip_indication_can_expire_stay_or_be_disabled` |
| DX-459 | Show gain reduction for individual insert slots | `every_dynamics_insert_reports_its_own_reduction_and_the_track_sums_them` · `insert_slots_show_their_own_gain_reduction_and_the_rule_switches_the_track_readout` |
| DX-460 | Choose how several dynamics readings are aggregated on the track meter | `gain_reduction_rule_is_stored_and_validated` · `insert_slots_show_their_own_gain_reduction_and_the_rule_switches_the_track_readout` |
| DX-461 | Choose an output path specifically for metering | `the_main_meter_can_follow_one_bus_without_moving_the_delivery_output` · `meter_source_selects_a_named_bus_and_clears` · `insert_slots_show_their_own_gain_reduction_and_the_rule_switches_the_track_readout` |
| DX-462 | Reorder I/O paths without changing track assignments | `reordering_paths_keeps_routes_and_survives_reopen` |
| DX-463 | Create an output path with a matching internal mixer bus automatically | `output_with_matching_bus_is_one_undo_and_keeps_unrelated_state` |
| DX-464 | Bind one physical output pair to multiple hardware destinations in setup | `a_fanout_feeds_two_physical_pairs_from_one_track_send` · `output_fanouts_and_subpaths_survive_rename_and_are_removed_with_their_paths` |
| DX-465 | Restore session-specific I/O configuration without replacing all application settings | `saved_session_output_map_restores_compatible_channels_and_reports_unavailable_ports` |
| DX-466 | Identify width conversion at an output path before playback | `diagnostics_follow_the_audio_path_and_clear_when_widths_match` · `conversion_notes_follow_the_engine_report_and_clear_when_matching` · `io_setup_shows_and_clears_a_live_width_conversion_note` |
| DX-467 | Select a dedicated audition output path | `a_dedicated_audition_path_survives_rename_and_reopen` · `a_generated_asset_is_auditioned_through_the_dedicated_output` · `a_generated_asset_preview_from_the_engine_reaches_only_its_cue_pair` · `a_queued_audition_carries_the_dedicated_output_pair` · `a_dedicated_audition_output_plays_on_its_pair_while_the_main_mix_keeps_playing` · `the_audition_selector_keeps_previews_off_the_main_output` |
| DX-468 | Route newly created audio paths to a chosen default bus | `defaults_drive_new_paths_and_new_track_routing` |
| DX-469 | Bind supported microphone preamps to hardware input paths | `two_mock_preamps_follow_renamed_input_paths_through_reopen` · `the_input_rows_bind_and_release_a_mock_preamp` |
| DX-470 | Adjust the linked hardware preamp's gain from its track | `linked_gain_reaches_the_mock_preamp_and_leaves_digital_trim_alone` · `the_linked_preamp_gain_widget_commands_the_mock_device_and_keeps_digital_trim` |
| DX-471 | Preserve live gains on connected preamp channels when opening a project | `keep_preamp_on_open_adopts_the_live_channel_gain_without_touching_the_saved_project` |
| DX-472 | Connect and use an authorized network control surface | `network_surface_identifies_banks_updates_faders_both_ways_and_reports_disconnect` · `osc_surface_matches_padded_network_order_and_rejects_oversized_frames` |
| DX-473 | Send mapped fader changes back to a MIDI control surface | `a_surface_gets_software_fader_feedback_but_its_echo_and_manual_move_do_not_loop` |
| DX-474 | Change which tracks a limited surface bank controls | `banking_a_limited_surface_moves_its_eight_strips_to_the_next_tracks` · `a_master_track_does_not_create_a_blank_surface_page` · `banking_clamps_to_the_last_page_inside_the_strip_map` · `the_bank_buttons_move_a_limited_surface_to_the_next_tracks` |
| DX-475 | Keep one selected track transcribed as new audio is added | `opted_in_track_transcribes_new_audio_while_disabled_track_stays_untouched` · `disabling_track_discards_in_flight_transcript_even_if_recognizer_returns_words` · `automatic_transcript_stays_on_the_enabled_track_even_when_audio_is_shared` |
| DX-476 | Correct transcript text without changing its source timing | `selected_transcript_result_can_be_corrected_from_its_labelled_editor` · `transcript_word_correction_preserves_both_endpoints_and_original_audio_on_reopen` |
| DX-477 | Analyze channels of a field recording independently for speech | `field_recording_transcribes_each_channel_with_distinct_timing_and_one_source` · `channel_transcripts_commit_atomically_and_keep_phrase_and_boundary_neighbors_on_the_same_channel` |
| DX-478 | Spot a transcript phrase from its original audio source | `spotting_a_two_word_phrase_places_only_its_original_source_range_at_the_edit_position` |
| DX-479 | Split audio clips at timed sentence or speaker changes | `transcript_separation_buttons_split_only_eligible_clips_in_the_edit_range_and_undo_together` |
| DX-480 | Transcribe media in the browser without opening or importing a project | `workspace_transcribes_external_speech_and_finds_only_the_matching_asset_after_restart` · `workspace_speech_cache_checks_source_revision_scope_and_cancellation` |
| DX-481 | Find an external file in the workspace by its spoken words | `workspace_transcribes_external_speech_and_finds_only_the_matching_asset_after_restart` · `workspace_speech_cache_checks_source_revision_scope_and_cancellation` |
| DX-482 | Correct a recorded channel name without changing the channel index | `workspace_renames_one_recorded_bwf_channel_without_changing_indices_metadata_or_pcm` |
| DX-483 | Search selected source roots for production-channel candidates without importing them | `workspace_finds_production_channels_only_in_selected_folders_without_importing_media` |
| DX-484 | Choose production metadata criteria used to match audio against a guide | `selected_guide_criteria_filter_overlapping_takes_and_guard_channel_replacement` |
| DX-485 | Expand timecode matches into alternate takes when channel labels are unavailable | `unlabeled_timecode_matches_create_switchable_alternate_takes_without_replacing_the_guide` |
| DX-486 | Import a pull-rate production source without resampling its frames | `import_reinterprets_pull_rate_audio_without_resampling_any_frames` |
| DX-487 | Control whether a clip-list selection changes the timeline edit selection | `edit_selection_follows_clip_list_only_when_enabled_in_preferences` |
| DX-488 | Separate matching takes across playlists in one operation | `track_context_menu_splits_and_expands_matching_takes` · `splitting_matching_takes_splits_every_covering_alternate_as_one_undo` |
| DX-489 | Preserve fully overlapped material on a playlist while editing | `a_fully_covered_clip_moves_to_an_alternate_playlist_when_the_preference_is_on` · `take_placement_preferences_apply_overlap_preservation` |
| DX-490 | Preserve fully covered takes automatically during recording | `a_complete_clip_covered_by_a_pass_moves_to_an_alternate_playlist` · `take_placement_preferences_apply_overlap_preservation` |
| DX-491 | Set the gain increment used by clip volume nudge | `applied_half_db_clip_gain_nudge_accumulates_and_reverses_on_linux_and_mac` |
| DX-492 | Choose the action for double-clicking an audio clip | `audio_clip_double_click_opens_the_applied_action_for_the_clicked_clip` |
| DX-493 | Choose whether MIDI clip double-click opens a docked or separate editor | `midi_clip_double_click_opens_the_same_clip_in_either_editor_host` |
| DX-494 | Set the default timebase for new tracks | `new_tracks_use_tick_defaults_and_keep_explicit_samples_on_linux_and_mac` |
| DX-495 | Insert new playlists at the top or bottom of the list | `playlist_insertion_preference_changes_order_without_changing_target_or_recent_playlists` |
| DX-496 | Reveal a target playlist automatically when sending material to it | `copying_or_moving_to_a_target_playlist_reveals_its_lane_in_the_same_undo` |
| DX-497 | Recall the originating track with a time selection memory | `selection_memory_restores_the_saved_track_when_enabled_after_reopening` |
| DX-498 | Name memory locations automatically from playback position | `naming_memory_locations_during_playback_follows_the_applied_preference_and_keeps_explicit_names` |
| DX-499 | Apply configurable crossfades at punch recording boundaries | `configured_punch_crossfades_fade_only_the_take_edges` · `take_placement_preferences_apply_overlap_preservation` |
| DX-500 | Use independently stored grid settings during Zoom Toggle | `separate_zoom_grid_restores_both_grids_and_does_not_move_clips_after_reopening` · `zoom_toggle_uses_the_applied_separate_grid_preference` |
| DX-501 | Keep pinned lanes at an independently chosen track height | `pinned_lane_height_follows_the_chosen_policy_and_unpinning_restores_the_track` |
| DX-502 | Apply a chosen default track color rule across newly created tracks | `layout_options_drive_pinned_height_and_type_colours` |
| DX-503 | Apply a chosen default color rule to new clips | `source_clip_color_rule_recolors_automatic_clips_and_keeps_explicit_ones` |
| DX-504 | Assign new marker colors automatically from a palette | `marker_color_preference_uses_palette_swatches_and_keeps_explicit_colors` |
| DX-505 | Keep or disable live recording automation writes by preference | `automation_record_preference_gates_generated_record_passes_but_not_playback` |
| DX-506 | Hear audio during fast forward and rewind | `audible_navigation_auditions_the_traversed_span_and_silent_navigation_only_locates` |
| DX-507 | Choose held or latched fast navigation | `fast_navigation_runs_at_its_own_rate_and_latch_stops_on_transport` |
| DX-508 | Choose fast navigation speed independent of play speed | `fast_navigation_runs_at_its_own_rate_and_latch_stops_on_transport` |
| DX-509 | Jump backward or forward by a custom musical interval | `a_saved_two_bar_step_preserves_the_beat_across_a_tempo_change` · `back_forward_preferences_apply_the_musical_step_to_the_toolbar` |
| DX-510 | Scroll by full track rows when using the wheel | `wheel_scrolling_snaps_to_lane_boundaries_only_when_enabled` |
| DX-511 | Record a momentary mute during a Touch pass | `automation_mute_touch_hold_renders_the_held_samples_and_preserves_other_events` |
| DX-512 | Arm an individual plugin parameter for live automation | `automation_armed_insert_gesture_records_and_replays_after_reopen` |
| DX-513 | Return one track's writing controls to existing automation during playback | `releasing_one_latch_matches_its_saved_curves_while_the_other_keeps_writing` |
| DX-514 | Suspend reading and writing independently for one automation lane | `pan_lane_read_and_write_suspend_independently_of_volume` |
| DX-515 | Maintain a glide destination through the next automation breakpoint | `glide_hold_reaches_a_volume_target_and_leaves_later_breakpoints_exact` · `glide_hold_preserves_separate_endpoints_on_segmented_pan_lanes` |
| DX-516 | Extend the last written automation value to an endpoint when stopping | `automation_write_to_end_extends_only_the_terminal_lane_once_and_preserves_later_points` |
| DX-517 | Write the current automation value back to the pass punch point | `automation_write_back_to_punch_holds_the_current_value_from_first_write_to_invocation` |
| DX-518 | Bypass and restore proposed automation values during preview | `automation_preview_audition_switch_preserves_proposals_for_commit` |
| DX-519 | Ride a VCA member at a fixed effective level while its master moves | `a_vca_member_ride_holds_effective_pcm_while_the_other_member_follows_the_master` |
| DX-520 | Commit VCA automation over a bounded selection | `bounded_vca_coalesce_preserves_gain_mute_audio_and_controller_data_outside` |
| DX-521 | Move or copy a send with its settings and automation | `send_transfer_preserves_routing_settings_and_retargets_all_three_lanes` |
| DX-522 | Find all tracks using a bus from its route selector | `bus_selector_reveals_input_output_and_send_users_then_restores_visibility` |
| DX-523 | Copy the current main mix settings to selected sends without rewriting their lanes | `current_mix_snapshot_changes_only_selected_send_settings` |
| DX-524 | Copy main pan and mute envelopes to corresponding send lanes | `copy_to_send_replaces_pan_and_mute_curves_without_touching_level` |
| DX-525 | Protect one plugin's written automation during a new pass | `automation_protect_keeps_the_curve_playing_while_another_insert_writes` |
| DX-526 | Start a primed automation pass at a chosen punch point after preroll | `automation_latch_punch_preserves_preroll_and_writes_at_the_exact_boundary` |
| DX-527 | Choose when a recorded trim pass merges into the main automation lane | `trim_coalesces_only_at_the_selected_trigger_with_equivalent_playback` |
| DX-528 | Merge copied automation points with the destination curve | `merge_automation_keeps_interleaved_points_and_all_audio_and_midi_clips` |
| DX-529 | Repeat automation to fill a range, including a partial final cycle | `repeat_automation_fills_complete_cycles_and_a_bounded_partial_cycle` |
| DX-530 | Detect an ambiguous or incompatible automation-type paste | `automation_type_paste_matches_the_exact_control_family_matrix` · `automation_type_paste_rejects_any_later_ambiguous_or_incompatible_row_before_editing` |
| DX-531 | Draw grid-timed periodic automation with a pencil gesture | `triangle_pattern_follows_a_musical_grid_and_commits_the_preview_in_one_edit` · `square_pattern_switches_mute_at_frame_grid_half_cycles_and_retains_the_edges` |
| DX-532 | Write send pan by moving its control during playback | `protocol_send_pan_drags_write_a_stereo_sweep_and_release_by_mode` |
| DX-533 | Extend or erase a mute event while holding its current state | `automation_mute_overwrite_holds_the_start_state_across_old_transitions` |
| DX-534 | Export a selected timeline range as a separate editable session | `range_copy_keeps_absolute_timing_alternate_playlists_and_full_linked_media` |
| DX-535 | Anchor automation at both ends of a session range export | `range_automation_anchors_both_edges_and_import_preserves_surrounding_ramps` |
| DX-536 | Preserve source folder structure in a portable session copy | `portable_session_copy_keeps_duplicate_names_in_separate_source_trees` |
| DX-537 | Copy compatible audio files without re-encoding | `session_copy_keeps_compatible_ordinary_import_bytes_and_embedded_metadata` |
| DX-538 | Recognize a moved or renamed source by its persistent media identity | `relink_finds_the_saved_audio_identity_after_rename_and_ignores_a_technical_match` |
| DX-539 | Deliberately relink to a compatible substitute with a different identity | `missing_audio_accepts_only_a_compatible_substitute_and_keeps_clip_offsets` |
| DX-540 | Map a donor session start to a chosen destination timecode | `session_data_maps_donor_timecode_with_all_playlists_and_automation_aligned` |
| DX-541 | Keep external media linked when importing tracks from another session | `session_data_import_can_link_or_copy_donor_audio` |
| DX-542 | Save and reuse track-attribute import profiles | `saved_session_import_profile_restores_selected_attributes_on_restart` |
| DX-543 | Save an interchange translation report with affected tracks and time ranges | `saves_selected_aaf_omissions_with_exact_destination_intervals_and_reasons` · `saves_the_translation_report_from_the_import_results_window` |
| DX-544 | Preserve editable clip gain in a delivered AAF | `linked_aaf_preserves_editable_mono_and_stereo_gain_with_unattenuated_sidecars` |
| DX-545 | Render fades into linked AAF handoff media | `linked_aaf_renders_only_the_crossfade_and_keeps_original_surrounding_media` |
| DX-546 | Export selected track edit lists and a plugin inventory in a configurable session report | `export_session_text_treats_an_empty_track_list_as_explicit_and_keeps_legacy_defaults` · `session_report_exports_two_checked_edit_lists_and_inserts_without_markers` |
| DX-547 | Remap the session monitor path to the local device | `a_reopened_surround_session_monitors_on_the_remapped_pair_without_changing_delivery` |
| DX-548 | Set the default channel format used to create paths | `input_and_output_defaults_create_paths_from_the_panel` · `independent_input_and_output_defaults_drive_named_paths` |
| DX-549 | Create paths with automatic assignments starting at available hardware channels | `automatic_channels_follow_assignments_and_stop_at_capacity` |
| DX-550 | Generate named mono subpaths for a stereo recording input | `stereo_parent_and_generated_mono_subpaths_capture_the_matching_persisted_take` |
| DX-551 | Reassign the physical channel order of an existing output path | `output_channel_order_is_applied_from_the_panel_without_changing_assignments` · `a_saved_channel_order_moves_each_signal_to_its_physical_connector` |
| DX-552 | Restore a named path category to hardware defaults | `matching_bus_output_and_reset_keep_unrelated_state` · `restoring_output_defaults_identifies_rerouted_tracks` |
| DX-553 | Recall distinct I/O settings when switching playback engines | `playback_engine_maps_recall_through_the_panel` |
| DX-554 | Organize track route menus by type, channel width or both | `route_menus_order_by_kind_width_or_both` · `output_menu_organizes_destinations_by_width_from_the_ui` |
| DX-555 | Diagnose unmapped output buses when opening a session | `opening_a_session_with_missing_routes_opens_the_repair_report` · `opening_a_session_reports_its_routing_problems_before_playback` |
| DX-556 | Record and route audio through auxiliary host endpoints alongside the primary device | `alsa_auxiliary_plays_two_separate_named_devices_and_records_the_named_input_through_reconnect` · `auxiliary_paths_bind_named_hardware_and_reject_conflicting_pairs_atomically` · `the_auxiliary_input_row_selects_the_hardware_path_even_with_a_same_named_bus` |
| DX-557 | Color-code routing paths consistently across track and send controls | `route_colors_follow_bus_identity_in_track_and_send_controls_after_rename_and_reopen` |
| DX-558 | See whether a group is fully, partly or additionally selected | `groups_panel_distinguishes_partial_full_and_extra_track_selection` |
| DX-559 | Filter the group list to Edit or Mix groups | `filtering_groups_shows_combined_groups_in_each_type_without_editing_memberships` |
| DX-560 | Suspend all group behavior and restore the previous enable states | `suspending_groups_keeps_faders_and_clip_edits_local_until_the_prior_groups_resume` |
| DX-561 | Delete currently enabled groups in one operation | `delete_active_groups_preserves_disabled_groups_and_all_member_tracks` |
| DX-562 | Reveal only the tracks in a chosen group | `showing_only_group_tracks_preserves_routing_selection_and_audio` · `show_only_group_tracks_reveals_members_from_the_groups_menu` |
| DX-563 | Assign stable group keys across several banks | `banked_group_keys_survive_save_and_address_same_letter_independently` |
| DX-564 | Toggle a group by its letter with group keyboard focus | `group_letters_toggle_only_with_groups_keyboard_focus` |
| DX-565 | Link tracks of a type through the built-in All group | `built_in_all_group_links_only_active_tracks_of_the_same_type` · `all_group_row_enables_same_type_fader_gestures` |
| DX-566 | Preserve linked fader offsets after a member hits its limit | `linked_faders_recover_their_offset_and_pcm_after_hitting_the_ceiling` |
| DX-567 | Resolve conflicting linked fader gestures using group precedence | `overlapping_mix_groups_move_a_shared_fader_once_using_the_groups_own_priority` |
| DX-568 | Select only members showing automation during a grouped automation edit | `grouped_automation_range_expands_only_to_automation_views` · `selector_drag_groups_matching_automation_views_from_its_origin_track` |
| DX-569 | Let chosen groups follow shared session-wide link settings | `shared_mix_links_change_only_following_groups_and_survive_project_reopen` |
| DX-570 | Link compatible plugin controls across a mix group | `mix_groups_link_matching_plugin_controls_in_the_configured_slot` |
| DX-571 | Link send level gestures by slot across a mix group | `mix_groups_link_send_level_changes_by_slot_and_preserve_offsets` |
| DX-572 | Detect partially overlapping hardware output assignments at setup time | `crossing_ranges_are_refused_while_contained_subpaths_are_allowed` |
| DX-573 | Inherit a color from a related route until explicitly overridden | `a_bus_inherits_its_aux_outputs_color_until_an_explicit_bus_color_overrides_it` |
| DX-574 | Choose whether arming an audio track leaves previous audio tracks armed | `exclusive_audio_arming_disarms_other_audio_tracks_but_leaves_midi_armed` |
| DX-575 | Switch Auto Input monitoring at the actual punch boundaries | `auto_input_follows_the_punch_span_and_input_only_hears_live_throughout` |
| DX-576 | Set and enable preroll and postroll independently from the timeline | `independent_roll_enables_change_only_the_active_side_of_the_punch` · `prepare_and_roll_toggles_are_available_on_the_transport_panel` · `prepare_and_cancel_queue_requests_and_roll_sides_toggle_independently` · `timeline_roll_markers_expose_both_sides_of_the_selection` |
| DX-577 | Choose whether looped audio takes create alternate playlists | `loop_passes_stay_on_one_playlist_with_earlier_passes_muted_when_asked` |
| DX-578 | Expand matching recorded takes into aligned playlists or tracks | `expanding_matching_takes_adds_aligned_playlists_and_one_undo_removes_them` · `track_context_menu_splits_and_expands_matching_takes` |
| DX-579 | Quantize MIDI input during an ordinary recording pass | `ordinary_midi_recording_quantizes_only_when_input_quantize_is_enabled` · `input_quantize_dialog_controls_the_ordinary_midi_recording_path` |
| DX-580 | Set how MIDI controllers release during merge recording | `a_latched_desktop_controller_take_keeps_the_physical_pedal_up_and_stops_overwriting_at_stop` · `midi_controller_overdub_preserves_the_performed_release_and_schedules_the_selected_policy` |
| DX-581 | Fit newly recorded MIDI clips to bar boundaries without shifting notes | `bar_fitted_midi_takes_preserve_the_performance_across_a_meter_change` · `fitting_does_not_overwrite_material_before_the_recording_pass` · `fit_midi_recordings_to_bars_is_a_checked_session_option` |
| DX-582 | Align captured MIDI with the simultaneously recorded instrument return | `midi_live_mode_aligns_a_delayed_instrument_return_without_moving_an_unrelated_take` |
| DX-583 | Distinguish incoming MIDI activity from MIDI track playback activity | `edit_toolbar_distinguishes_live_input_from_native_midi_clip_playback` |
| DX-584 | Identify played chords in a live MIDI input display | `edit_toolbar_tracks_routed_keys_and_updates_its_chord_as_notes_change` |
| DX-585 | Play and record live notes from the computer keyboard | `computer_keys_monitor_and_record_until_key_up_or_window_blur` · `computer_keyboard_keeps_its_route_across_device_rescans` |
| DX-586 | Keep multiple QuickPunch regions linked to one continuous pass source | `two_quick_punch_regions_share_one_continuous_source_with_their_handles` · `quick_punch_records_two_regions_on_one_continuous_take` |
| DX-587 | Retain transport and audio-track record arming independently between takes | `stop_preserves_each_record_lock_independently_for_the_next_native_play` |
| DX-588 | Mark tracks eligible for TrackPunch before individual arming | `trackpunch_eligibility_is_separate_from_arming` · `two_rolling_track_punches_write_only_their_own_callback_intervals` · `track_context_menu_splits_and_expands_matching_takes` |
| DX-589 | Prepare DestructivePunch media to a configured minimum length | `destructive_punch_preparation_pads_to_the_configured_minimum_and_blocks_short_arming` · `take_placement_preferences_apply_overlap_preservation` |
| DX-590 | Set a default note-on velocity for manual note insertion | `each_pencil_note_uses_the_current_insertion_velocity` |
| DX-591 | Edit linked copies of a MIDI clip through mirrored editing | `linked_midi_copies_mirror_notes_until_an_edit_is_made_with_mirroring_off` · `a_locked_copy_prevents_half_applied_mirrored_edits` · `mirrored_midi_edits_only_linked_copies_when_enabled` |
| DX-592 | Use an independent musical grid in the MIDI editor | `the_roll_keeps_its_own_grid_when_reopened` |
| DX-593 | Select notes by pitch using the piano-roll keyboard | `piano_keys_select_all_notes_of_a_pitch_and_extend_across_adjacent_pitches` |
| DX-594 | Change the event density of a drawn MIDI controller gesture | `pencil_intervals_stay_fixed_in_time_across_a_tempo_change` · `controller_pencil_preference_changes_density_of_the_same_half_second_gesture` |
| DX-595 | Navigate to visible MIDI controller events with Tab to Transients | `tab_only_considers_the_requested_controller_on_the_selected_clip_and_channel` · `tab_to_transients_visits_visible_sustain_and_notes_in_both_directions` |
| DX-596 | Traverse individual MIDI notes in time with the arrow keys | `alternate_arrows_step_through_chord_tones_and_extend_selection_without_editing_notes` |
| DX-597 | Duplicate selected MIDI notes at a new pitch in one gesture | `one_octave_duplicate_gesture_preserves_the_originals_and_every_other_note_field` |
| DX-598 | Choose if playback chases notes whose onsets precede the playhead | `held_notes_are_chased_only_on_tracks_that_enable_it` |
| DX-599 | Apply real-time quantization to MIDI playback | `playback_quantization_snaps_the_sounding_attack_and_bypass_restores_it` · `midi_real_time_quantize_bypass_preserves_the_configured_grid_and_stored_note` |
| DX-600 | Keep a real-time MIDI delay fixed in milliseconds across tempo changes | `fixed_midi_delay_stays_twenty_milliseconds_across_a_tempo_change` · `baking_millisecond_delay_preserves_sample_positions_across_a_tempo_change` · `midi_real_time_properties_switches_between_fixed_and_musical_delay` |
| DX-601 | Preview notes at their real-time transformed positions in the editor | `piano_roll_previews_transpose_and_delay_without_editing_the_source_notes` |
| DX-602 | Shift the origin of quantization by an exact musical offset | `midi_operations_quantize_shifts_the_half_note_grid_by_a_quarter` |
| DX-603 | Quantize only near-grid or far-from-grid MIDI events | `midi_operations_quantize_include_and_exclude_windows_select_near_or_far_notes` |
| DX-604 | Quantize MIDI and audio clip starts together in a mixed edit | `one_mixed_quantize_aligns_audio_starts_and_selected_midi_attacks_with_one_undo` |
| DX-605 | Recall the timing, duration and velocity settings saved with a groove | `two_grooves_recall_independent_slider_values_and_comments_after_reopen` · `timing_only_grooves_from_older_documents_keep_their_default_behavior` · `groove_recall_reloads_two_sets_of_sliders_and_applies_their_edits` |
| DX-606 | Adjust MIDI release velocities independently of attack velocities | `change_release_velocity_offsets_note_offs_without_editing_attacks` |
| DX-607 | Apply a velocity transform, bounded randomization and limits in one operation | `change_velocity_scales_then_randomizes_and_enforces_final_limits_on_selected_notes` |
| DX-608 | Remove same-pitch note overlaps without changing other durations | `trimming_same_pitch_overlaps_leaves_other_notes_and_existing_gaps_alone` |
| DX-609 | Convert sustain-pedal holds to editable MIDI note lengths | `duration_can_convert_sustain_holds_and_optionally_remove_processed_events` |
| DX-610 | Ramp note duration smoothly across a selected passage | `duration_ramp_uses_the_chosen_curve_without_moving_note_attacks` |
| DX-611 | Write step-input tuplets with adjustable note length within each step | `midi_step_input_writes_three_eighty_percent_notes_in_two_quarter_steps` |
| DX-612 | Restore chosen performance attributes while keeping other edits | `restore_performance_can_limit_itself_to_chosen_attributes` |
| DX-613 | Trim several selected MIDI note releases with one edge drag | `dragging_one_selected_release_changes_only_the_selected_note_lengths` |
| DX-614 | Set the start of a selected set of notes using an exact typed position | `a_typed_musical_start_moves_the_selected_notes_by_one_exact_delta` |
| DX-615 | Trim velocity directly on a note when velocity stalks overlap | `dragging_a_chord_tones_body_with_alt_changes_only_its_velocity` |
| DX-616 | Add a controlled overlap with Change Duration Legato | `legato_settings_apply_both_overlap_and_gap_at_the_next_attack` |
| DX-617 | Repeat clip labels across waveform channels | `display_on_all_channels_repeats_only_names_with_room_in_the_waveform` |
| DX-618 | Keep track-header selection separate from edit targets when unlinked | `unlinked_header_selection_controls_track_height_while_the_edit_range_cuts_another_track` |
| DX-619 | Select all visible track material directly from a timebase ruler | `double_clicking_a_linked_timebase_ruler_selects_visible_audio_and_midi_material` |
| DX-620 | Convert a time range to explicit clip objects and back | `converting_edit_ranges_and_clip_objects_respects_overlap_policy_and_keeps_material` |
| DX-621 | Capture edit selection boundaries from the moving playhead | `up_and_down_capture_exact_edit_boundaries_while_playback_keeps_advancing` |
| DX-622 | Nudge the entire edit selection while leaving the material in place | `nudge_range_shortcuts_move_only_the_edit_endpoints_by_the_nudge_value` |
| DX-623 | Shrink the selection start to the next edit point | `shrinking_the_edit_start_steps_only_through_strictly_internal_boundaries` |
| DX-624 | Move an edit selection to an adjacent visible track without extending it | `registered_selection_movement_skips_hidden_and_collapsed_tracks` · `commands_focus_moves_the_edit_range_past_a_hidden_track` |
| DX-625 | Mark an edit selection using two scrub gestures | `scrub_then_shift_scrub_selects_the_exact_release_boundaries_in_both_directions` |
| DX-626 | Slide an independent timeline range by dragging it as a unit | `an_unlinked_ruler_range_can_be_drawn_and_slid_two_seconds_without_moving_the_edit` |
| DX-627 | Pan the timeline horizontally by dragging a timebase ruler | `middle_dragging_a_timebase_ruler_pans_without_locating_or_changing_selections` |
| DX-628 | Resize the session overview vertically | `resizing_the_session_overview_trades_vertical_space_with_the_lanes_at_the_same_zoom` |
| DX-629 | Nudge source material within fixed clip boundaries | `nudging_audio_contents_moves_the_transient_with_fixed_bounds_and_stops_at_both_source_edges` |
| DX-630 | Drag audio between tracks with the same total channel count | `dragging_a_stereo_clip_onto_two_selected_mono_tracks_spreads_its_channels` |
| DX-631 | Fit a multitrack audio edit to a separate timeline range with one shared ratio | `tce_uses_one_edit_to_timeline_ratio_for_staggered_clips_on_two_tracks` |
| DX-632 | Fit a clip dragged from the clip list to a selected edit interval | `dropping_a_clip_list_file_inside_the_edit_selection_fits_it_to_both_boundaries` |
| DX-633 | Control the level of a selected internal bus with a master fader | `master_output_selector_controls_only_the_assigned_bus_and_its_return` |
| DX-634 | Run master inserts after the master fader | `master_insert_receives_the_fader_level_on_main_and_bus_paths` |
| DX-635 | Duplicate a master fader without two controls acting on the same path | `duplicate_master_starts_inactive_and_can_control_a_different_bus_independently` |
| DX-636 | Deactivate one track's output assignment while keeping its path and automation | `inactive_output_keeps_its_route_automation_and_independent_send` · `floating_output_deactivation_retains_its_destination_and_automation` |
| DX-637 | Send a separate cue mix directly to a physical output pair | `a_hardware_cue_send_controls_only_the_named_device_pair_after_reopen` · `configured_cue_pairs_get_the_smallest_device_layout_that_fits_them` |
| DX-638 | Identify pre-fader sends directly in the mixer and edit assignments | `collapsed_sends_show_and_change_pre_and_post_fader_modes` |
| DX-639 | Open and retain separate output controls for several tracks | `separate_output_windows_keep_each_tracks_controls_available` |
| DX-640 | Change an output destination from its floating control | `floating_output_destination_updates_the_track_selector_and_preserves_the_fader` · `floating_send_destination_updates_the_slot_and_preserves_its_envelope` |
| DX-641 | View the aggregate destination signal from an output or send window | `bus_destination_meter_reports_the_sum_and_drops_a_muted_contribution` · `floating_send_displays_the_snapshots_destination_peak` |
| DX-642 | Inspect total mix delay in session settings | `total_mix_delay_reports_track_and_return_inserts_and_refreshes_after_removal` · `session_setup_displays_the_latest_reported_total_mix_delay` |
| DX-643 | Inspect reported insert delay and applied compensation per track | `strip_delay_snapshot_distinguishes_reported_insert_delay_from_compensation` · `mix_strip_shows_processor_delay_and_compensation_for_each_track` |
| DX-644 | Display and enter delay compensation values in samples or milliseconds | `delay_units_convert_readouts_and_enter_equivalent_offsets_without_changing_storage` |
| DX-645 | Match bus and hardware input meter timing to audio presentation independently | `bus_and_hardware_input_meter_timing_follow_the_output_independently` · `session_setup_toggles_bus_and_raw_input_meter_timing_independently` |
| DX-646 | Add or bypass a signed manual compensation offset for one track | `signed_manual_delay_offsets_shift_one_track_and_bypass_preserves_the_offset` |
| DX-647 | Disregard one track's reported plugin delay while keeping compensation enabled | `disregarding_one_reported_delay_keeps_its_effect_running_and_other_tracks_aligned` |
| DX-648 | Identify tracks whose delay exceeds available compensation | `a_plugins_bogus_latency_is_capped` · `strip_delay_snapshot_distinguishes_reported_insert_delay_from_compensation` · `mix_strip_shows_processor_delay_and_compensation_for_each_track` |
| DX-649 | Choose whether an armed track follows output compensation while monitoring | `armed_monitor_alignment_can_be_forced_without_shifting_playback` · `delay_section_forces_compensation_for_a_single_armed_input` |
| DX-650 | Compensate freshly recorded MIDI against an audible delayed mix | `midi_record_offset_aligns_a_performance_played_with_a_delayed_backing` · `record_delay_preferences_drive_their_controls_and_apply_the_commands` |
| DX-651 | Edit a surround track's panner from a floating output control | `floating_surround_position_changes_the_target_pcm_and_mixer_strip` |
| DX-652 | Directly adjust center-channel contribution from the surround panner | `surround_center_control_switches_to_phantom_center_and_survives_reopen` |
| DX-653 | Adjust a track's LFE send level from the surround controls | `surround_lfe_control_only_changes_its_channel_and_is_hidden_without_lfe` |
| DX-654 | Snap a surround pan position directly to a speaker | `snapping_to_a_rear_speaker_moves_pcm_and_preserves_the_floor_snap_height` |
| DX-655 | Constrain a surround panner move to one axis | `shift_drag_locks_a_surround_axis_and_an_ordinary_drag_moves_both` |
| DX-656 | Pan between independent front and rear positions along a defined trajectory | `the_surround_path_interpolates_independent_endpoints_and_can_pick_only_two_speakers` · `the_output_window_sets_both_path_endpoints_and_discrete_routing` |
| DX-657 | Set independent front, rear and front-to-back divergence | `front_rear_and_depth_divergence_change_distinct_speaker_powers` · `output_window_exposes_independent_front_rear_and_depth_divergence` |
| DX-658 | Choose the contribution of discrete side speakers in a 7.1 layout | `side_contribution_replaces_the_discrete_side_channel_with_a_power_matched_phantom` · `the_output_side_contribution_control_moves_signal_into_neighboring_speakers` |
| DX-659 | Edit independent channel-based surround position and divergence curves | `independent_surround_curves_render_identically_in_playback_and_bounce` · `edit_view_draws_separate_surround_depth_and_divergence_breakpoints` |
| DX-660 | Write a timed surround pan glide by choosing its destination during playback | `writes_a_one_second_glide_from_the_playhead_and_replays_the_same_motion_after_reopen` · `output_window_writes_a_timed_glide_with_the_transport_running` |
| DX-661 | Choose how the insert menu groups plugins | `plugin_menu_grouping_is_committed_as_a_desktop_preference` · `regrouping_insert_menus_keeps_a_built_in_and_hosted_plugin_identity` |
| DX-662 | Make chosen default EQ and dynamics processors directly available in insert menus | `preferred_effects_reopen_from_the_insert_menu_after_restart` |
| DX-663 | Move or duplicate an insert across tracks with state and automation intact | `an_automated_insert_copies_independently_and_moves_with_identical_playback_and_one_undo` |
| DX-664 | Retarget an open plugin editor to a different track or insert | `a_plugin_editor_retargets_in_place_and_edits_only_its_new_slot` |
| DX-665 | Compare current plugin settings with the last recalled settings | `recalled_and_working_presets_alternate_native_pcm_without_changing_undo_history` |
| DX-666 | Route a hosted plugin's auxiliary output to its own track input | `native_clap_aux_output_menu_monitors_and_records_only_the_chosen_port` |
| DX-667 | Copy a plugin settings snapshot directly to a compatible instance | `copied_plugin_settings_replay_on_another_instance_without_changing_its_curve_or_route` |
| DX-668 | Recall a saved preset from the insert selector | `populated_slot_recalls_named_user_and_session_presets_without_opening_editor` |
| DX-669 | Save portable plugin parameter layouts for a control surface | `exported_plugin_layout_rebinds_two_controls_in_another_surface_profile` |
| DX-670 | Link a chosen subset of channels inside a multi-mono insert | `linked_quad_channels_share_edits_and_undo_without_affecting_other_outputs` |
| DX-671 | Drop an edited timeline clip onto a compatible third-party sample input | `dropping_a_trimmed_gain_adjusted_clip_feeds_an_actual_clap_sample_input` |
| DX-672 | Restore host-only inserts when leaving a low-latency DSP mode | `tracking_dsp_switches_armed_inserts_restores_host_state_and_keeps_the_wet_return` · `tracking_dsp_controls_report_an_unavailable_backend_and_save_the_host_pin` |
| DX-673 | Apply low-latency DSP mode to dependent paths automatically | `tracking_dsp_propagates_to_related_returns_and_recovers_from_insert_capacity` · `tracking_dsp_plan_follows_bus_edges_once_and_ignores_disconnected_or_pinned_returns` |
| DX-674 | Identify inserts that can run on the selected DSP backend before loading them | `insert_chooser_marks_only_backend_supported_effects_and_loads_the_requested_dsp_version` · `prospective_dsp_insert_checks_the_layout_after_replacing_the_insert` |
| DX-675 | Locate inserts, sends and outputs affected by exhausted DSP resources | `tracking_dsp_propagates_to_related_returns_and_recovers_from_insert_capacity` · `tracking_dsp_mixer_insert_exposes_direct_inherited_and_capacity_reasons` · `tracking_dsp_routes_lose_and_recover_independent_send_and_output_allocations` · `tracking_dsp_send_and_output_controls_keep_destinations_and_explain_capacity` |
| DX-676 | Open an AAF sequence directly from Workspace | `workspace_opens_a_generated_aaf_in_session_data_and_cancel_keeps_the_project` |
| DX-677 | Create a folder in the current Workspace location | `workspace_creates_and_opens_a_named_folder_and_preserves_a_conflicting_folder` |
| DX-678 | Browse two independent folders in separate Workspace windows | `two_workspace_windows_navigate_independently_and_preserve_the_first_selection` |
| DX-679 | Index media recursively and refresh changed metadata | `workspace_index_reuses_unchanged_headers_after_restart_and_rebuilds_every_file` |
| DX-680 | Sort browser assets by several metadata columns | `workspace_sorts_folder_audio_by_duration_then_rate_without_replacing_the_selected_file` |
| DX-681 | Maintain catalog comments separately from embedded file comments | `workspace_refreshes_the_embedded_comment_in_two_catalogs_and_keeps_each_annotation` |
| DX-682 | Move or copy Workspace files using the drop destination and volume | `workspace_drop_moves_on_one_volume_copies_with_modifier_and_prompts_for_conflicts` · `workspace_drop_through_folder_picker_copies_to_another_volume_without_source_write_access` |
| DX-683 | Duplicate selected media in place from Workspace | `workspace_duplicates_two_selected_files_with_unique_names_and_leaves_originals_intact` |
| DX-684 | Combine text terms with either-match and all-match semantics | `workspace_combines_filename_terms_using_any_or_all_within_the_selected_folder` |
| DX-685 | Match text within a chosen media metadata field using explicit operators | `workspace_applies_author_prefix_and_comment_exclusion_independently_of_filenames` |
| DX-686 | Find previously indexed assets while their media volume is offline | `workspace_searches_two_persisted_libraries_while_one_is_disconnected_and_recovers_its_rows` |
| DX-687 | Mark individual media assets as favorites within a library | `workspace_favorites_filter_survives_restart_and_reacts_to_removing_a_file` |
| DX-688 | Create and rearrange folders inside a catalog independently of source media | `workspace_reopens_nested_catalog_folders_and_moves_references_without_moving_media` |
| DX-689 | Relink a moved source directly from its catalog entry | `workspace_relinks_a_moved_catalog_asset_in_place_and_previews_its_new_path` |
| DX-690 | Place a known offline catalog asset as a placeholder that resolves when available | `workspace_restores_a_saved_offline_catalog_clip_in_place_and_plays_it_when_the_library_returns` |
| DX-691 | Reuse browser waveform data for read-only files across restarts | `workspace_reuses_read_only_file_peaks_after_restart_and_invalidates_them_on_edit` |
| DX-692 | Analyze a library audio file for native tempo before importing it | `workspace_estimates_loop_tempo_keeps_one_shots_in_seconds_and_clears_analysis` |
| DX-693 | Start auditioning from a point within the browser waveform | `workspace_auditions_after_the_first_waveform_transient_without_moving_project_transport` |
| DX-694 | Audition matching split stereo files together | `workspace_previews_split_stereo_in_channel_order_and_can_audition_just_the_selection` |
| DX-695 | Adjust and meter preview gain without changing the mix | `workspace_preview_gain_and_channel_meters_leave_the_playing_project_mix_unchanged` |
| DX-696 | Repeat a selected file continuously in loop preview | `workspace_loop_preview_repeats_exact_passes_then_normal_preview_ends_after_one` |
| DX-697 | Start preview automatically when moving between browser results | `workspace_auto_preview_follows_keyboard_and_pointer_results_and_leaves_the_project_playing` |
| DX-698 | Audition a one-shot against a playing project | `workspace_preview_gain_and_channel_meters_leave_the_playing_project_mix_unchanged` |
| DX-699 | Control session playback and browser preview separately from the keyboard | `workspace_keyboard_routes_preview_and_project_playback_independently_from_text_input` |
| DX-700 | Pause and resume an individual background media job | `task_manager_pauses_one_copy_allows_another_to_finish_and_resumes_the_same_output` |
| DX-701 | Explain why a background media job failed from Task Manager | `task_manager_retains_the_missing_source_reason_while_an_unrelated_media_copy_completes` |
| DX-702 | Resume a pending media import when its session is reopened | `saved_audio_import_resumes_remaining_managed_copies_once_when_the_session_reopens` |
| DX-703 | Inspect grouped background tasks and their individual file progress | `task_manager_groups_two_media_batches_with_live_progress_and_distinct_file_results` |
| DX-704 | Run a higher-priority media task before resuming background indexing | `workspace_priority_copy_finishes_before_the_running_index_resumes_and_publishes` |
| DX-705 | Show task activity and failures from the edit toolbar | `edit_toolbar_reports_idle_active_and_failed_copies_and_opens_their_task_manager` |
| DX-706 | Retrieve results beyond the Workspace display limit | `workspace_announces_the_full_count_and_pages_to_media_beyond_two_thousand_entries` |
| DX-707 | Rate external media assets before importing them | `workspace_ratings_persist_on_external_files_and_distinguish_them_before_import` |
| DX-708 | Edit a supported audio file's embedded comment from Workspace | `workspace_edits_the_embedded_broadcast_wave_comment_without_rewriting_other_chunks` |
| DX-709 | Add an external directory to the sound library without copying its media | `workspace_registers_two_sound_library_folders_and_removes_one_without_copying_media` |
| DX-710 | Convert imported media to the session bit depth | `import_audio_converts_to_session_depth_preserving_alignment_bwf_and_native_copy` |
| DX-711 | Apply configurable fades between imported REX slices | `native_rex_slices_keep_their_authored_timing_and_playback_with_fades_on_or_off` · `native_rex_dialog_applies_saved_fade_defaults_and_uses_native_tempo` |
| DX-712 | Choose bit depth and reduction dither when exporting individual clips | `clip_export_selects_pcm_precision_and_dithers_only_integer_reductions` |
| DX-713 | Exchange a MIDI passage with another application over the system clipboard | `midi_clipboard_commands_copy_an_smf_and_paste_notes_at_the_selected_insertion_point` |
| DX-714 | Preserve playlist group relationships when importing donor tracks | `session_data_preserves_imported_playlist_groups_without_linking_unrelated_tracks` |
| DX-715 | Match several donor tracks to existing destinations by name | `session_data_previews_name_matches_and_imports_only_the_approved_destinations` |
| DX-716 | Overlay a donor playlist on an existing edit while retaining material outside overlaps | `session_data_overlays_only_covered_material_on_the_active_playlist` |
| DX-717 | Choose rendered or original audio for an AAF effect operation | `aaf_import_resolves_original_or_rendered_effect_audio_at_the_same_edit` |
| DX-718 | Bring an AAF track's continuous volume automation in as editable points | `aaf_import_option_preserves_editable_track_volume_and_its_rendered_ramp` |
| DX-719 | Bring timeline markers into a session from an AAF | `aaf_import_dialog_can_select_timeline_markers_independently_of_audio_tracks` |
| DX-720 | Align outgoing AAF edits to whole picture frames | `aaf_export_aligns_adjacent_cuts_to_picture_frames_and_keeps_the_session_samples` |
| DX-721 | Include subframes and user timestamps in a track edit-list report | `export_session_text_round_trips_subframes_and_the_independent_user_timestamp` |
| DX-722 | Import a clip group as a reusable item before placing it on the timeline | `clip_group_import_can_reopen_and_place_independent_instances_from_the_clip_list` |
| DX-723 | Open a session with incompatible media names using safe copies and a rename report | `open_session_can_recover_portable_names_and_report_colliding_sources` |
| DX-724 | Convert ordinary WAV imports to Broadcast Wave on request | `wav_import_preference_changes_the_managed_broadcast_header_without_changing_audio` |
| DX-725 | Apply an offline process to every occurrence of a chosen clip | `offline_all_occurrences_shares_one_render_across_playlists_and_keeps_other_offsets` · `clip_list_choice_renders_every_matching_occurrence_without_editing_a_different_offset` |
| DX-726 | Normalize several clips using one analysis result while keeping separate files | `normalize_together_uses_one_peak_for_separate_exported_clips` |
| DX-727 | Save and recall presets for an offline processor | `offline_preset_reopens_in_a_fresh_app_and_reproduces_the_render` |
| DX-728 | Render a reverse delay or reverb with one offline action | `reverse_offline_delay_places_the_echo_before_the_unchanged_source_impulse` · `offline_delay_reverse_control_renders_a_leading_echo` |
| DX-729 | Render the entire source while retaining the trimmed timeline range | `whole_source_effect_keeps_the_trim_and_both_edges_reveal_processed_media_after_reopen` · `whole_source_checkbox_prints_untrimmed_media_under_a_trimmed_edit` |
| DX-730 | Retain offline reverb or delay tails in selected blank time | `selected_blank_time_keeps_a_real_delay_tail_without_replacing_the_next_clip` · `retain_tails_checkbox_prints_a_delay_into_selected_blank_time` |
| DX-731 | Preserve editable clip gain when rendering a clip-by-clip effect | `offline_gain_retains_editable_clip_gain_and_applies_it_once_after_reopen` · `keep_clip_gain_checkbox_prints_the_effect_with_gain_controls_left_editable` |
| DX-732 | Process two mono tracks as an offline stereo pair | `stereo_pair_delay_routes_repeats_to_aligned_mono_files_and_reopens_portably` · `stereo_pair_control_assigns_matching_mono_clips_and_prints_a_right_side_echo` |
| DX-733 | Compare dry and processed audition without changing what Render applies | `preview_bypass_switches_both_ways_and_a_dry_audition_still_renders_the_effect` · `bypass_switches_the_audition_without_restarting_its_sample_cursor` |
| DX-734 | Change the order of clip effect stages | `reordering_clip_eq_and_dynamics_changes_measured_playback_and_the_reopened_render` · `clip_effect_order_control_changes_the_measured_signal` |
| DX-735 | Toggle a clip effect section while retaining its settings | `clip_eq_bypass_keeps_the_compressor_and_restores_the_configured_response` |
| DX-736 | Adjust clip effect input trim before the EQ and dynamics | `clip_effects_input_trim_changes_detector_activity_but_output_gain_does_not` · `clip_effects_input_trim_is_independent_and_survives_reopening` · `clip_effects_shows_independent_input_trim_and_output_gain_values` |
| DX-737 | Invert an individual clip's polarity non-destructively before its effects | `clip_input_polarity_toggles_undoes_and_preserves_the_original_source` · `clip_input_polarity_nulls_a_matching_clip_and_preserves_its_shared_source` · `clip_effects_polarity_checkbox_follows_the_selected_clip` |
| DX-738 | Shape input with clip-level filters independent of its EQ bands | `clip_input_cuts_and_eq_bypass_are_stored_independently` · `clip_input_cuts_shape_the_signal_when_eq_is_bypassed_and_leave_neighbor_audio_alone` · `clip_effects_input_cut_controls_remain_on_when_eq_is_bypassed` |
| DX-739 | Edit an EQ band's frequency and gain on a clip response graph | `dragging_clip_eq_band_changes_its_response_and_undoes_the_whole_gesture` |
| DX-740 | Apply an expander or gate to a single clip | `clip_gate_settings_copy_and_switch_without_overwriting_compressor_settings` · `clip_gate_attenuates_quiet_audio_without_processing_the_neighbor_clip` · `clip_dynamics_selector_applies_gate_to_the_selected_clip_only` |
| DX-741 | Read which effect sections are active directly from a clip | `clip_effects_status_reports_configured_sections_under_bypass` · `clip_effects_status_distinguishes_eq_dynamics_and_bypassed_sections` |
| DX-742 | Edit one exterior stretch region while anchoring the opposite warp boundary | `exterior_warp_keeps_opposite_anchors_and_pcm_fixed` · `elastic_properties_moves_an_exterior_transient` |
| DX-743 | See which clips actually have active elastic processing | `processing_state_marks_only_the_clip_with_a_warp` |
| DX-744 | Identify a stretch segment outside the selected processor's supported range | `preview_flags_only_the_out_of_range_segment_and_correction_keeps_the_other_side` · `exterior_check_uses_the_selected_processor_limits` · `elastic_properties_identifies_the_unsupported_segment_and_allows_correction` |
| DX-745 | Reset a clip's timing while retaining its warp anchor locations | `reset_retains_original_source_anchors_across_undo_reopen_and_a_new_warp` · `reset_legacy_uniform_timing_preserves_source_offset_and_undo` |
| DX-746 | Attenuate an elastic clip before the stretch processor | `elastic_input_attenuates_the_actual_processor_input_and_keeps_gain_controls_editable` · `elastic_input_before_varispeed_keeps_timing_and_can_be_cleared` · `exterior_attenuation_is_applied_before_resampling_and_leaves_fixed_audio_intact` · `elastic_properties_applies_input_attenuation_without_moving_the_clip_or_track_gain` |
| DX-747 | Adapt elastic audio when moving it between tracks with different processing modes | `moving_live_elastic_audio_adapts_to_rendered_mode_then_keeps_standalone_pcm` · `processor_adaptation_keeps_modern_exterior_timing_and_undo` · `dragging_elastic_audio_between_modes_preserves_the_clip_footprint_and_prints_playback` |
| DX-748 | Extract a MIDI or instrument track directly from source audio | `extraction_creates_an_audible_instrument_at_source_time_and_mutes_only_the_source_clips` · `audio_extraction_dialog_mutes_the_source_and_creates_an_audible_instrument_in_place` |
| DX-749 | Convert audio to MIDI by dropping it onto an instrument track | `audio_drop_sounds_on_the_existing_instrument_at_the_drop_time_and_keeps_the_source` · `dragging_audio_onto_an_instrument_converts_in_place_and_audio_onto_audio_still_moves` |
| DX-750 | Extract percussive MIDI hits using onset and level rather than pitched tracking | `percussive_extraction_copies_broadband_hits_with_timing_velocity_and_no_stereo_cancellation` · `edit_copy_special_percussion_as_midi_is_reachable_and_pastes_velocity_ordered_hits` |
| DX-751 | Choose whether audio-to-MIDI extraction preserves clip boundaries | `individual_and_consolidated_extraction_preserve_note_timing_and_the_gap_across_a_tempo_change` · `audio_extraction_dialog_preserves_two_editable_clip_boundaries_and_the_gap` |
| DX-752 | Separate a standalone audio file without a project edit | `stem_file_needs_no_project_and_placed_audio_survives_cache_clear_and_reopen` |
| DX-753 | Audition a synchronized subset of separated stems together | `stem_window_auditions_individual_stems_and_a_synchronized_subset_through_a_seek` |
| DX-754 | Drag aligned separated stems onto existing tracks | `dragging_two_stem_results_places_them_on_existing_tracks_aligned_at_drop` |
| DX-755 | Clear cached results without removing already placed stems | `stem_file_needs_no_project_and_placed_audio_survives_cache_clear_and_reopen` · `stem_window_auditions_individual_stems_and_a_synchronized_subset_through_a_seek` |
| DX-756 | Identify clips that peak beyond full scale during elastic rendering | `elastic_render_overs_warn_only_on_the_affected_clip_and_clear_after_rerender` |
| DX-757 | Reset edited analysis events and detection sensitivity to their source defaults | `resetting_analysis_restores_source_events_and_default_sensitivity_without_touching_audio` |
| DX-758 | Move a loop as a unit from any of its repetitions | `moving_from_a_middle_repetition_shifts_the_whole_loop_and_preserves_pcm` · `grabbing_a_middle_loop_repetition_moves_every_repeat_as_one_edit` |
| DX-759 | Resize a loop from its outer edge by adding or removing repetitions | `resizing_a_loop_preserves_its_period_and_partial_pcm_across_undo_and_reopen` · `trimming_the_outer_loop_edge_adds_and_removes_partial_repetitions_in_one_undo` |
| DX-760 | Change the length of one loop unit while keeping the loop's outer span | `trimming_the_first_loop_unit_refills_four_seconds_and_keeps_the_last_partial_repeat` · `trimming_the_first_repetition_repeats_the_shorter_unit_inside_the_original_loop_span` |
| DX-761 | Make a clip group from a range containing partial clips and silence | `range_group_moves_partial_audio_and_trailing_silence_after_reopen` · `grabbing_a_partial_range_group_moves_its_audio_and_trailing_gap_together` |
| DX-762 | Nest groups and ungroup only the outer layer | `nested_groups_move_together_and_ungroup_one_level_at_a_time_after_reopen` |
| DX-763 | Trim an entire clip group nondestructively across member tracks | `trimming_a_mixed_group_restores_audio_handles_and_original_midi_after_reopen` |
| DX-764 | Fade across the outer boundary of a clip group as one object | `external_group_crossfade_spans_internal_edits_without_changing_any_member_fades_or_positions` |
| DX-765 | Apply a group gain envelope independently of member clip gains | `group_gain_is_continuous_across_members_and_clears_without_changing_their_gain_curves` |
| DX-766 | Switch each selected track to its next or previous playlist | `shift_arrow_cycles_each_edit_track_from_its_own_playlist` |
| DX-767 | Transfer a clip between compatible alternate playlist lanes on different tracks | `alternate_transfer_preserves_clip_identity_and_rejects_incompatible_or_active_lanes` · `dragging_an_alternate_clip_between_tracks_preserves_the_main_playlists_and_undoes_once` |
| DX-768 | Hide and reveal individual alternate lanes from the Track List | `track_list_can_hide_and_reveal_one_alternate_playlist_lane` |
| DX-769 | Cycle a selected audio range through its adjacent takes without switching the main playlist | `range_audition_cycles_three_takes_and_restores_exact_original_boundaries` · `the_playlist_selector_auditions_the_selection_without_switching_the_main_playlist` |
| DX-770 | Create a pre-splice or post-splice crossfade from a range abutting the edit | `a_selection_abutting_the_splice_crossfades_only_on_its_side` · `the_fades_shortcut_previews_and_applies_a_crossfade_abutting_the_splice` |
| DX-771 | Offset one crossfade curve within the overlap while retaining its opposite curve | `incoming_crossfade_offset_moves_its_gain_onset_inside_an_unchanged_overlap` |
| DX-772 | Refit a connected crossfade when nudging one contributing clip | `nudging_one_crossfade_clip_refits_the_measured_overlap_then_removes_its_transition` |
| DX-773 | Open HEVC picture in a supported movie container | `ffmpeg_hevc_main_and_main10_play_and_scrub_in_presentation_order` |
| DX-774 | Ingest OP1a MXF picture and its embedded audio together | `op1a_movie_import_keeps_numbered_picture_and_embedded_pcm_aligned` |
| DX-775 | Set a picture engine raster independent of imported media dimensions | `rendered_movie_keeps_a_fixed_canvas_for_two_original_picture_sizes` · `video_window_presents_two_source_sizes_at_the_chosen_picture_raster` |
| DX-776 | Match new picture imports to the session's established video rate | `importing_with_a_picture_rate_match_rejects_mismatches_before_editing` · `video_window_enables_picture_rate_matching_and_reports_the_reference` |
| DX-777 | Warn when the video rate and session timecode rate differ | `frame_rate_mismatch_compares_fractional_rates_and_ignores_drop_frame_numbering` · `matching_the_timecode_rate_clears_the_warning_and_keeps_the_picture` |
| DX-778 | Choose playback quality to reduce video processing work | `draft_picture_shows_the_same_frame_with_fewer_pixels_without_moving_edits` · `draft_converts_a_quarter_as_many_pixels_and_preserves_the_full_source_frame` |
| DX-779 | Change external picture color independently of the desktop viewer | `external_picture_output_negotiates_ordered_frames_changes_color_and_recovers_from_disconnect` · `video_viewer_encodes_a_generated_color_chart_in_srgb_and_display_p3` |
| DX-780 | Import several picture clips with a chosen gap between them | `batch_picture_import_preserves_order_and_exact_gaps_in_one_undo` · `video_import_dialog_accepts_multiple_files_and_a_keyboard_entered_gap` |
| DX-781 | Place picture at its embedded movie timecode during import | `embedded_movie_timecode_maps_source_frames_to_an_exact_project_sample` · `video_import_dialog_switches_between_embedded_timecode_and_an_explicit_position` |
| DX-782 | Replace the active picture playlist during import while retaining alternate edits | `replacing_picture_changes_only_the_active_playlist_and_undo_restores_the_cut` · `video_import_dialog_can_replace_a_chosen_active_playlist` |
| DX-783 | Place imported picture assets again directly from the clip list | `dragging_a_picture_file_from_the_clip_list_places_the_same_movie_on_a_video_track` |
| DX-784 | Hide video entries from the clip list while keeping audio and MIDI visible | `hiding_video_clip_list_rows_keeps_audio_midi_and_timeline_content` |
| DX-785 | Align picture range selections and pasted video edits to complete frames | `a_picture_lane_drag_and_the_regular_paste_menu_align_to_frames` · `picture_selection_and_paste_use_frames_while_audio_remains_sample_precise` |
| DX-786 | Keep synchronized audio and video aligned when a paste snaps to a picture frame | `mixed_picture_and_audio_drag_selection_pastes_with_an_accessible_shift_notice` · `mixed_paste_reports_one_shift_for_picture_and_reference_audio_and_refuses_incomplete_edits` |
| DX-787 | Preserve video source references when exporting and importing a clip group | `portable_clip_group_restores_picture_and_audio_as_one_editable_group` |
| DX-788 | Choose stretch or letterbox behavior for mixed picture aspect ratios | `video_fit_preserves_differing_picture_aspects_and_stretch_fills_the_same_viewport` |
| DX-789 | Zoom the edit timeline to picture clips directly from the video overview | `overview_fits_an_offscreen_clip_then_several_adjacent_clips_to_edit_width` |
| DX-791 | Configure a picture buffer at the start of playback | `a_delayed_picture_buffer_prepares_frames_before_aligned_audio_starts` |
| DX-792 | Control timecode overlay style and placement | `timecode_appearance_controls_keep_the_position_value_and_restore_the_rendered_style` |
| DX-793 | Include several ordered audio mixes as separate streams in one movie | `ordered_movie_mixes_have_independent_content_and_the_same_picture_duration` · `bounce_movie_dialog_keeps_the_user_order_of_audio_mixes` |
| DX-794 | Export an audio-only MOV from the movie bounce workflow | `audio_only_mov_uses_the_requested_mix_and_keeps_exact_sample_bounds` · `bounce_movie_dialog_can_exclude_existing_picture_and_keep_the_sample_range` |
| DX-795 | Pass through eligible compressed picture while replacing its sound | `source_picture_preserves_compressed_packets_and_rejects_a_trimmed_range` · `bounce_movie_dialog_offers_source_packets_and_visible_timecode_as_distinct_choices` |
| DX-796 | Transcode bounced picture using a chosen supported codec and bitrate mode | `h264_quality_and_bitrate_targets_preserve_frame_order_and_audio_sync` · `bounce_movie_dialog_selects_h264_and_a_target_picture_bitrate` |
| DX-797 | Burn session timecode into bounced picture frames | `burn_timecode_draws_the_start_and_last_labels_only_into_enabled_picture` · `bounce_movie_dialog_offers_source_packets_and_visible_timecode_as_distinct_choices` |
| DX-798 | Encode movie delivery using the configured video color space | `rec709_delivery_signals_and_converts_black_and_white_to_the_selected_range` · `bounce_movie_dialog_signals_the_chosen_rec709_range` |
| DX-799 | Produce a companion MP3 alongside a lossless master in one bounce | `companion_mp3_encodes_the_same_render_and_reports_publication_independently` · `the_bounce_dialog_delivers_a_lossless_master_and_its_companion_mp3` |
| DX-800 | Drive a Word Clock output at the project sample rate | `alsa_clock_reference_locks_to_observed_edges_and_word_output_drives_an_independent_follower` · `hardware_clock_controls_follow_actual_alsa_lock_loss_and_use_the_project_rate` |
| DX-801 | Limit which timecode positions an external transport may address | `an_invalid_drop_frame_label_keeps_the_saved_bounds_and_clear_restores_unrestricted_input` · `external_timecode_span_admits_only_in_range_locates_across_midnight` |
| DX-802 | Choose a Feet+Frames rate independently of the SMPTE counter | `feet_frames_rate_changes_spot_and_the_film_counter_without_changing_smpte` |
| DX-803 | Fine-tune session speed and the clock output using a continuous override | `internal_clock_override_scales_pcm_and_emitted_midi_pulses_until_bypassed` · `playback_engine_clock_override_changes_native_pcm_and_preserves_the_bypassed_ratio` |
| DX-804 | Choose whether online recording starts at lock or at the selected range | `online_recording_waits_for_lock_or_selected_start_and_captures_exact_audio` |
| DX-805 | Send addressed MIDI Machine Control transport commands | `addressed_mmc_play_and_stop_reach_one_virtual_device_without_moving_the_local_transport` |
| DX-806 | Take one external machine offline while keeping another connected | `taking_either_external_machine_offline_leaves_the_other_available` · `an_offline_mmc_endpoint_does_not_dispatch_queued_messages` |
| DX-807 | Require stable external timecode for a configured interval before starting | `online_transport_requires_the_configured_stable_frames_at_two_reference_rates` |
| DX-808 | Display and enter hundredth-frame offsets in the Spot dialog | `spot_preserves_a_quarter_frame_when_reopened_and_switched_to_whole_frames` |
| DX-809 | Auto-spot a clip to a stopped external deck's position | `a_spot_gesture_uses_the_selected_stopped_deck_and_falls_back_when_it_moves` |
| DX-810 | Add deck-specific servo preroll to a local preroll interval | `deck_servo_preroll_adds_to_local_preroll_without_moving_edit_boundaries` |
| DX-811 | Start synchronized deck playback from the deck or the DAW cursor | `deck_playback_honors_both_leaders_and_waits_for_both_acknowledgments` |
| DX-812 | Rehearse a bounded external layback without recording on the deck | `deck_rehearsal_monitors_only_selected_channels_for_the_bounded_range_without_recording` · `a_bounded_deck_rehearsal_preserves_the_edit_and_blocks_recording` |
| DX-813 | Record an exact remote Auto Edit range announced by an external controller | `remote_auto_edit_records_exact_armed_audio_and_rejects_incomplete_ranges` |
| DX-814 | Ignore remote record-arm commands without disabling local arming | `protected_remote_deck_arm_requests_leave_local_record_enables_available` |
| DX-815 | Move a multichannel object cluster from a common anchor while preserving channel offsets | `moving_a_cluster_translates_linked_channels_and_an_unlinked_channel_moves_independently` · `output_window_edits_anchor_rotation_scale_and_independent_channel_coordinates` |
| DX-816 | Rotate a spatial channel cluster around its anchor | `rotating_a_cluster_changes_speaker_levels_without_rewriting_local_coordinates` · `output_window_edits_anchor_rotation_scale_and_independent_channel_coordinates` |
| DX-817 | Scale width, depth and height of a spatial cluster independently | `width_scaling_preserves_depth_and_height_and_all_scale_values_survive_reopen` · `output_window_edits_anchor_rotation_scale_and_independent_channel_coordinates` |
| DX-818 | Rotate or orbit a spatial cluster at a musical subdivision | `a_cluster_turns_once_per_bar_through_a_tempo_change_and_seeks_consistently` |
| DX-819 | View object positions from several independent room perspectives | `renderer_projects_the_same_objects_from_top_side_and_tilted_views` |
| DX-820 | Retain a speaker-placement guide while inspecting a spatial scene | `renderer_switches_speaker_grid_and_blank_guides_without_changing_pcm` |
| DX-821 | Derive object height from movement using a selectable height mode | `automatic_height_follows_a_horizontal_path_and_retains_manual_elevation` · `output_window_switches_between_manual_and_position_derived_height` |
| DX-822 | Restrict an object's presentation to a selected speaker zone | `an_object_stays_in_the_selected_front_speaker_zone_after_moving_to_the_rear` · `output_controls_expand_the_object_marker_without_moving_its_center` · `changing_a_playing_objects_zone_updates_the_existing_mixer_on_the_next_block` |
| DX-823 | Set object extent independently of its position | `object_extent_spreads_signal_without_moving_the_center_and_survives_reopen` · `output_controls_expand_the_object_marker_without_moving_its_center` |
| DX-824 | Calculate and commit editable height automation from existing horizontal pan curves | `committing_automatic_height_matches_multichannel_pcm_and_exposes_an_editable_lane` · `output_window_commits_automatic_height_to_the_editable_height_lane` |
| DX-825 | Transfer object pan automation between a compatible panner plugin and native track lanes | `mapped_object_pan_curves_round_trip_between_a_clap_panner_and_the_native_mixer` · `the_panner_editor_copies_position_from_a_real_hosted_insert_using_explicit_axes` |
| DX-826 | Give several audio tracks a shared object with one metadata controller | `shared_object_audio_sums_while_metadata_follows_exactly_one_controller` · `renderer_can_share_an_object_and_promote_its_other_metadata_controller` |
| DX-827 | Record received object position updates into track automation | `renderer_positions_record_only_the_addressed_object_and_replay_from_ordinary_automation` · `recording_enabled_in_the_renderer_captures_timed_poses_from_the_tcp_peer` |
| DX-828 | Connect an external spatial renderer and report its connection state | `renderer_reports_a_real_link_loss_then_reconnects_with_routing_intact` |
| DX-829 | Validate session sample and timecode rates against the configured renderer | `renderer_reports_audio_rate_and_drop_frame_mismatches_and_accepts_a_compatible_session` |
| DX-830 | Import available bed and object input assignments from a connected renderer | `renderer_import_keeps_named_formats_and_reports_conflicts_without_reassigning_a_bus` · `renderer_window_imports_remote_bed_and_objects_and_shows_the_unrelated_name_conflict` |
| DX-831 | Generate an initial set of bed and object paths for an internal renderer | `renderer_defaults_keep_their_addresses_and_do_not_repurpose_existing_bus_names` · `renderer_creates_repeatable_bed_and_object_input_paths_from_the_window` |
| DX-832 | Mute all beds or all objects independently for monitor playback | `renderer_mutes_bed_and_object_pcm_independently_without_changing_the_document` |
| DX-833 | Control a renderer monitor feed with its own master fader and inserts | `renderer_monitor_source_opens_bounce_for_its_own_mastered_feed` · `renderer_monitor_device_and_bus_bounce_share_the_master_filter_and_fader` |
| DX-834 | Compare current renderer trim and downmix settings with defaults for new sessions | `renderer_monitor_compares_session_and_new_defaults_before_copying_each_scope` · `renderer_monitor_trim_and_downmix_change_device_pcm_without_changing_authored_mix` |
| DX-835 | Recall portable renderer trim and downmix presets by name | `two_named_renderer_presets_export_and_recall_in_an_independent_session` |
| DX-836 | Punch in object audio and metadata together | `renderer_punch_commits_matching_audio_and_object_curves_with_one_undo` |
| DX-837 | Inspect an ADM master's timing, beds and object count before import | `adm_master_inspection_shows_timing_bed_and_objects_before_cancel` |
| DX-838 | Link imported ADM tracks to the original multichannel master | `linked_adm_master_reopens_logical_channels_and_reports_a_missing_original` |
| DX-839 | Apply only panning metadata from an ADM master to existing media | `adm_motion_only_rebases_automation_without_replacing_trimmed_dialogue` |
| DX-840 | Route a live spatial re-render back into a matching track input | `renderer_return_panel_assigns_matching_tracks_and_keeps_an_offline_subscription` · `renderer_returns_deliver_aligned_stereo_and_surround_through_the_live_callback` · `renderer_return_profiles_keep_identity_and_exact_format_on_reopen` |
| DX-841 | Deliver an ADM master and several renderer output versions in one job | `adm_delivery_bundle_writes_sample_aligned_stereo_and_surround_and_rolls_back_collisions` |
| DX-842 | Choose the source of program-level metadata for immersive delivery | `adm_export_dialog_switches_program_settings_without_replacing_session_scene` · independent FFmpeg and XML checks |
| DX-844 | Inspect numbered Ambisonics components in I/O setup | `io_setup_lists_numbered_ambisonic_components_in_the_rendered_channel_order` |
| DX-845 | Keep track timebase, input and solo-safe state after Commit | `commit_retains_track_timebase_input_and_solo_safe_without_running_rendered_inserts_twice` · `commit_menu_retains_tick_timebase_input_and_solo_safe` |
| DX-846 | Extend or merge committed clips based on actual insert tails | `commit_merges_bridging_tails_and_captures_the_full_reported_insert_chain` |
| DX-847 | Choose whether Commit renders volume, mute and pan or carries them as editable automation | `commit_can_bake_or_retain_volume_pan_and_mute_automation_with_equivalent_pcm` |
| DX-848 | Choose independently whether Commit copies sends and group memberships | `commit_independently_copies_send_routing_and_group_memberships` |
| DX-849 | Place committed tracks together after the last source track | `grouped_commit_places_nonadjacent_sources_in_project_order_after_the_last_source` |
| DX-850 | Commit a pan-rendered result per distinct destination channel width | `pan_render_commit_prints_each_destination_width_once_with_the_original_route_pcm` |
| DX-851 | Commit tracks receiving a plugin's auxiliary outputs together with their source | `commit_routing_prints_two_aligned_clap_return_stems_only_when_included` |
| DX-852 | Freeze an auxiliary track from its routed audio | `auxiliary_freeze_caches_routed_impulses_and_insert_tails_with_live_mix_alignment` |
| DX-853 | Freeze or unfreeze eligible tracks by type across the session | `freeze_by_type_processes_only_eligible_tracks_and_reverses_as_one_transaction` · `track_menu_freezes_the_selected_type_and_shows_the_session_count` |
| DX-854 | Choose whether track-file bounce includes volume and pan automation | `track_bounce_can_include_or_omit_live_volume_and_pan_automation` · `track_menu_bounce_browses_and_exports_without_committing_a_track` |
| DX-855 | Record an internal submix on an audio track while riding its source faders | `mixer_bus_recording_captures_the_submix_and_a_live_source_fader_ride` |
| DX-856 | Open Bounce Mix from a routing selector with its source already selected | `routing_selectors_bounce_their_assigned_buses` |
| DX-857 | Deliver a single summed mono bounce from a multichannel source | `mono_bounce_sums_both_stereo_channels_into_one_file` |
| DX-858 | Bounce standalone AAC audio with selectable encoding quality | `bounce_dialog_writes_standalone_aac_with_constant_bitrate_or_variable_quality` |
| DX-859 | Set MP3 bitrate and encoding quality for a bounce | `mp3_bounce_dialog_writes_the_selected_cbr_and_resolves_the_quality_preset` |
| DX-860 | Default a bounce location to a named folder relative to the saved session | `saved_default_bounce_folder_follows_the_project_after_a_move` · `bounce_dialog_recalls_a_default_subfolder_from_the_moved_session` |
| DX-861 | Pack several mix sources into one interleaved broadcast WAV with stem labels | `bounce_dialog_packs_stereo_and_surround_stems_in_the_named_channel_order` |
| DX-862 | Choose session bit depth from the New Session dialog | `new_session_depth_survives_saving_and_reopening` |
| DX-863 | Create a saved session in one of several remembered locations | `saved_projects_use_selected_roots_and_keep_managed_media_there` |
| DX-864 | Apply an I/O profile during session creation | `new_session_chooser_applies_two_different_profiles_before_any_tracks_exist` |
| DX-865 | Show a session launcher at startup or after closing a session | `restarting_and_closing_apply_independent_launcher_preferences_and_open_real_sessions` |
| DX-866 | Choose WAV or AIFF as the format for new recorded takes | `sessions_reopen_wav_and_aiff_takes_after_moving_them_from_the_capture_folder` · `float_aiff_and_wav_take_files_checkpoint_and_split_on_whole_frames` |
| DX-867 | Record multichannel tracks as interleaved or linked mono files | `split_and_interleaved_takes_reopen_with_one_clip_and_matching_channel_routing` · `split_take_streams_distinct_channels_and_preserves_a_completed_part_on_failure` |
| DX-868 | Identify and export a report of missing plugins when opening a session | `opening_a_session_reports_and_exports_missing_plugins_without_changing_slots` · `missing_plugin_report_opens_with_the_session_and_exports_from_the_dialog` |
| DX-869 | Move a session opened from a transfer volume onto playback storage | `workspace_opens_an_independent_session_copy_from_transfer_storage` |
| DX-870 | Convert existing audio to a chosen format and depth when saving a session copy | `converting_a_session_copy_reencodes_mixed_sources_without_changing_the_original` |
| DX-871 | Include linked video files in a self-contained session copy | `a_portable_session_copy_preserves_two_same_named_movies_without_the_originals` |
| DX-872 | Save a session template into a named category that is browsable from New Session | `saved_templates_remain_browsable_in_their_categories_after_preferences_reload` |
| DX-873 | Include reusable audio, MIDI and picture in a session template | `media_template_keeps_audio_midi_and_decodable_picture_independent` |
| DX-874 | Save a session title and production credits independently of its filename | `metadata_inspector_updates_tempo_and_preserves_credits_across_save_as` |
| DX-875 | Display the session tempo range in the metadata inspector | `metadata_inspector_updates_tempo_and_preserves_credits_across_save_as` |
| DX-876 | Attach notes to specific shared-project revisions | `shared_project_versions_keep_distinct_notes_and_edit_only_the_selected_version` |
| DX-877 | Set where shared-project media is cached | `project_cache_preference_reopens_offline_and_preserves_the_last_writable_location` |
| DX-878 | Free a closed project's local cache and restore it from the remote copy | `closed_shared_project_cache_recovers_from_unchanged_share_without_removing_other_files` |
| DX-879 | Set the default scrollable duration of a new Edit window | `fit_can_include_a_longer_default_edit_extent` |
| DX-880 | Change the vertical pitch scale in a MIDI Notes view | `pitch_fit_resizes_rows_and_preserves_edit_targeting` |
| DX-881 | Magnify one audio track's waveform without resizing its lane | `waveform_track_zoom_keeps_lane_heights_and_global_zoom_independent` · `per_track_waveform_scale_changes_the_waveform_but_not_the_lane_height` |
| DX-882 | Match the waveform scales of all tracks to the topmost audio track | `matching_waveform_scales_follows_the_reordered_audio_tracks` · `matching_waveform_scales_uses_the_first_audio_track_in_the_scrolled_view` |
| DX-883 | Fit the whole project and reset vertical data scales in one action | `full_session_fit_resets_waveform_zoom_without_changing_horizontal_fit` |
| DX-884 | Stretch an audio clip directly from its edge with a pitch-preserving trim tool | `alt_trim_stretches_either_edge_without_changing_pitch_and_undo_restores_the_source` |
| DX-885 | Audition a clip edge while trimming it | `shift_trim_audition_commits_the_release_edge_in_one_undo_step` |
| DX-886 | Shuttle the first two selected tracks at keyboard-selected speeds | `shuttle_renders_only_the_first_two_selected_tracks_forward_and_backward` · `the_shuttle_command_auditions_without_editing_the_selection` |
| DX-887 | Create a track directly from blank Edit or Mix space using the last track settings | `direct_creation_remembers_the_last_successful_track_settings` · `double_click_below_the_last_track_reuses_the_last_creation_settings` · `shift_double_click_right_of_the_last_strip_creates_audio_with_the_last_width` |
| DX-888 | Change track channel width with compatibility checks | `checks_alternate_playlist_audio_and_hosted_insert_before_changing_any_track` · `resizing_preserves_compatible_plugins_routes_and_send_settings` |
| DX-889 | Duplicate each selected track several times in one operation | `duplicate_repeats_each_track_in_one_undoable_operation` |
| DX-890 | Duplicate the active playlist without alternate playlists | `duplicate_copies_current_and_alternate_playlists_independently` |
| DX-891 | Duplicate a VCA member into an independent track with its effective automation | `independent_vca_duplicate_keeps_rendered_volume_and_mute` |
| DX-892 | Hide a MIDI part in one editor without hiding the track elsewhere | `hiding_a_part_changes_only_this_midi_editor` |
| DX-893 | Prioritize limited playback voices by track order | `a_two_voice_limit_follows_track_order_and_releases_a_disabled_voice` · `the_transport_panel_sets_and_clears_the_playback_voice_limit` |
| DX-894 | Hold a palette swatch while selecting other tracks and clips | `a_held_swatch_can_be_reused_for_new_track_and_clip_selections` |
| DX-895 | Adjust the tint of Edit and Mix strips without changing their assigned colors | `brightness_and_saturation_repaint_both_windows_and_keep_the_track_color` |
| DX-896 | Open or close sibling and nested folders in one action | `folder_disclosure_can_scope_to_siblings_or_a_subtree` |
| DX-897 | Edit descendant clips from a closed folder's overview | `clear_from_closed_folder_edits_visible_members_and_undoes_together` · `selecting_the_folded_overview_and_clearing_edits_the_tracks_it_represents` |
| DX-898 | Select tracks that share a folder parent without selecting nested descendants | `selecting_siblings_uses_the_immediate_parent_even_with_active_edit_groups` · `track_context_menu_selects_only_siblings_of_the_clicked_track` |
| DX-899 | See audio and MIDI activity in a collapsed Basic Folder | `collapsed_basic_folder_shows_audio_and_midi_activity_from_its_children` |
| DX-900 | Save and recall a folder preset with its nested member tracks | `folder_preset_restores_nested_tracks_and_busses_with_one_undo` · `folder_preset_dialog_can_save_the_folder_alone_and_recall_it` |
| DX-901 | Include audio and MIDI media from a selected range in a track preset | `a_track_preset_carries_audio_and_midi_media_after_the_source_project_is_gone` |
| DX-902 | Save a track preset's default recall choices | `saved_recall_choices_apply_automation_and_comments_only` |
| DX-903 | Place a track preset's media at a chosen timeline offset | `recalled_preset_media_moves_to_each_chosen_timeline_offset` |
| DX-904 | Create and connect a preset-loaded receiving track from an output selector | `inserts_a_preset_aux_in_the_existing_output_path_with_one_undo` · `output_selector_inserts_an_aux_from_a_preset` |
| DX-905 | Import several track presets together as one edit | `import_presets_keeps_file_order_and_undoes_every_track_as_one_edit` · `import_track_presets_uses_the_file_picker_order` |
| DX-906 | Zoom and scroll through a narrow BPM range in the Tempo Editor | `zooming_and_panning_bpm_changes_only_vertical_graph_coordinates` |
| DX-907 | Express an authored tempo using a chosen beat note value | `reopened_tempo_shows_its_authored_dotted_quarter_rate` |
| DX-908 | Reshape a just-drawn tempo curve before committing it | `a_pencil_curve_and_its_midpoint_remain_a_preview_until_the_handle_is_released` |
| DX-909 | Scale only selected tempo events by dragging vertically | `drawing_a_tempo_selection_then_dragging_scales_only_that_group_and_undo_restores_it` |
| DX-910 | Stretch the horizontal spacing of tempo changes while retaining their BPM values | `stretching_selected_tempo_events_resizes_absolute_intervals_at_the_same_rates` |
| DX-911 | Nudge a selected group of tempo changes while preserving their spacing | `selected_tempo_nudge_uses_the_musical_increment_and_reverses_without_rate_drift` |
| DX-912 | Switch the timeline between equal musical spacing and equal sample spacing | `musical_spacing_keeps_equal_bars_equal_across_tempo_changes_and_selects_the_same_clip` |
| DX-913 | Identify the meter change that follows a shortened measure in the ruler | `the_meter_ruler_marks_a_partial_measure_and_only_that_measure` |
| DX-914 | Choose the metronome click interval for a meter change | `metronome_pulses_follow_the_explicit_subdivision_in_six_eight` |
| DX-915 | Renumber musical bars without moving any event | `renumbering_round_trips_positions_without_moving_conductor_or_clip_events` |
| DX-916 | Transpose a passage as part of inserting a key change | `diatonic_key_change_preserves_scale_degrees_chromatic_alterations_and_note_timing` |
| DX-917 | Constrain existing notes to the scale of a new key | `constraining_a_key_changes_only_chromatic_onsets_within_its_passage` |
| DX-918 | Exempt a drum or trigger track from key-change transformations | `unpitched_tracks_keep_every_note_through_both_key_change_edits_after_reopening` |
| DX-919 | Trim the duration of a note from the score | `dragging_score_note_duration_updates_the_midi_note_and_playback_once` |
| DX-920 | Select specific notes across staves for a score edit | `score_marquee_deletes_only_the_notes_selected_across_two_staves` |
| DX-921 | Transpose selected notes by dragging them vertically on the staff | `score_drag_transposes_selected_notes_across_staves_in_one_undo` |
| DX-922 | Audition the pitches inserted or moved in the Score Editor | `score_audition_requests_inserted_and_dragged_pitches_only_when_enabled` · `virtual_audition_sounds_only_on_its_target_while_transport_is_stopped` · `callback_releases_audition_before_retargeting_and_after_timeout` · `virtual_audition_release_does_not_end_a_physically_held_note` |
| DX-923 | Set note duration and velocity defaults for score entry | `score_entry_defaults_apply_dotted_and_grid_durations_with_selected_velocity` |
| DX-924 | Automatically show rests in the score view | `score_shows_exact_partial_rests_and_a_silent_measure_without_editing_midi` · `cropped_score_measures_follow_the_session_meter_boundary` |
| DX-925 | Choose whether overlapping notes are engraved with ties or truncated at the next onset | `score_overlap_mode_changes_the_written_boundary_and_ties_only_on_its_part` · `canvas_paints_an_overlap_tie_only_when_the_part_keeps_durations` |
| DX-926 | Share notation display defaults across parts with track-specific overrides | `score_setup_default_grid_updates_only_inheriting_parts_after_reopening` · `score_follow_setup_keeps_explicit_source_timing_separate` |
| DX-927 | Configure the score page size and orientation | `print_score_uses_saved_page_size_and_orientation` |
| DX-928 | Set physical staff size and independent print margins | `print_score_preserves_physical_staff_height_and_asymmetric_margins` · `score_print_measurements_display_equivalent_inches` |
| DX-929 | Set independent spacing between staves and systems | `print_score_controls_staff_and_system_spacing_independently` |
| DX-930 | Show the score's saved title and composer in the editor | `score_editor_credits_follow_saved_text_and_independent_visibility` |
| DX-931 | Show a final double bar at the end of the written score | `final_double_bar_ends_both_staves_at_the_last_occupied_measure` |
| DX-932 | Freeze a Score Editor's view while navigating the Edit window | `score_holds_its_passage_and_scroll_until_follow_edit_is_enabled` |
| DX-933 | Choose a score view's playback scrolling policy independently of the Edit window | `score_playback_scroll_modes_are_independent_of_edit_scrolling` |
| DX-934 | Keep the Score Editor above other editing windows | `score_topmost_holds_over_a_focused_midi_event_list` |
| DX-935 | Target note drawing to a chosen part in a multitrack piano roll | `the_pencil_inserts_in_its_assigned_part_over_another_parts_note` |
| DX-936 | Identify held notes and recognized chords from live MIDI input | `routed_live_keys_show_a_note_a_chord_and_unrecognized_notes_until_release` |
| DX-937 | Keep a second piano roll on a different passage while a targeted roll follows Edit | `a_pinned_editor_keeps_its_passage_while_the_primary_editor_follows_edit` |
| DX-938 | Select sharp or flat spellings in the piano roll | `spelling_switch_renames_black_keys_without_editing_midi` |
| DX-939 | Limit visible piano-roll rows to the pitches used by displayed parts | `used_pitch_mode_removes_unused_rows_and_accepts_notes_in_a_new_row` |
| DX-940 | Color piano-roll notes by velocity | `velocity_coloring_tracks_live_velocity_edits_without_changing_track_color` |
| DX-941 | Show a piano roll's timebase and conductor rulers independently | `local_rulers_align_conductor_events_to_notes_without_changing_edit_rulers` |
| DX-942 | Adjust note quantization from the piano-roll toolbar | `toolbar_strength_scales_the_note_onset_correction` |
| DX-943 | Send beat clock to simultaneous MIDI destinations with independent offsets | `loopback_clock_outputs_keep_their_offsets_and_remove_the_first_without_restarting_the_second` · `clock_panel_applies_two_named_loopback_destinations` |
| DX-944 | Bind several MIDI control surfaces to independent port pairs and strip ranges | `multiple_surfaces_own_disjoint_strip_ranges_and_reject_duplicate_bindings` · `two_simulated_surfaces_move_only_the_tracks_in_their_own_strip_ranges` · `two_surface_routes_queue_their_own_actions_without_swallowing_each_other` · `the_surface_selector_edits_the_chosen_surface_and_leaves_the_others_alone` |
| DX-945 | Select a supported control mapping for a MIDI surface | `two_surface_charts_apply_the_same_fader_input_to_the_chosen_control` · `the_surface_mapping_selector_applies_the_chosen_control_chart` |
| DX-946 | Remove one entry from the recent session list | `removing_one_recent_survives_loading_saved_preferences` |
| DX-947 | Add supported same-rate media in its native container to a mixed-format session | `native_import_keeps_mixed_pcm_file_bytes_and_clip_playback_after_save` · `native_import_refuses_resampling_and_does_not_save_replaced_audio` |
| DX-948 | Reuse a managed session's waveform peaks across reopen | `managed_session_reuses_peaks_and_rebuilds_missing_or_stale_cache` |
| DX-949 | Enable or disable cloud backup for an existing local project | `cloud_backup_copies_the_project_and_media_then_disable_leaves_the_local_copy` |
| DX-950 | Omit regenerable elastic renders from a portable session copy | `portable_copy_regenerates_omitted_elastic_audio_from_its_saved_warp` |
| DX-951 | Package selected global plugin or fade presets alongside a session copy | `save_copy_packages_selected_presets_and_installs_them_into_a_clean_profile` |
| DX-952 | Attach the current Sketch to a saved session copy | `save_copy_attaches_the_current_sketch_only_when_requested` |
| DX-953 | Keep version-specific checkpoints while aging out older autosaves | `automatic_retention_is_per_version_and_keeps_restorable_milestones_offline` |
| DX-954 | Rename a saved project version while retaining its revision history | `renaming_a_closed_version_preserves_its_identity_and_another_open_version` |
| DX-955 | Remove a single saved checkpoint from a version's history | `removing_the_middle_checkpoint_keeps_both_neighbors_restorable_offline` |
| DX-956 | Leave a shared project as a collaborator | `collaboration_project_list_leaves_only_the_selected_membership` |
| DX-957 | Magnify time directly from a timebase ruler | `zooming_from_a_timebase_ruler_anchors_the_click_and_fits_the_drag` |
| DX-958 | Recall the last used horizontal scale when reentering Zoom Toggle | `last_scale_reuses_a_zoomed_view_at_a_different_range` |
| DX-959 | Switch selected tracks to specified data views during Zoom Toggle | `zoom_toggle_distinguishes_notes_view_and_restores_the_midi_clip_thumbnail` · `zoom_toggle_restores_only_the_changed_track_views_after_reopening` |
| DX-960 | Collapse the edit range to an insertion after zooming to it | `zoom_toggle_uses_the_applied_range_preference` · `collapsing_the_range_keeps_the_fit_and_respects_timeline_linking` |
| DX-961 | Lock tool subtypes while continuing to switch edit tools by keyboard | `grabber_shortcut_cycles_subtypes_until_the_keyboard_lock_is_on` |
| DX-962 | Extend the current selection to a marker or memory location | `shift_click_on_a_ruler_marker_extends_the_selected_tracks` · `shift_click_on_a_memory_number_extends_through_the_saved_range` |
| DX-963 | Delete a different clip while preserving the active edit selection | `delete_clip_and_keep_selection_preserves_the_edit_and_undo_restores_the_clip` |
| DX-964 | Automatically number pieces made by Separate | `separated_clip_numbering_follows_the_applied_editing_preference` |
| DX-965 | Fill a gap from the previous clip or the next clip independently | `one_sided_trim_fills_a_selected_gap_from_its_chosen_clip` · `one_sided_trim_stops_when_the_source_handle_runs_out` |
| DX-966 | Clear the front clip layer or every layer in a selected range | `front_layer_clear_reveals_the_bed_while_regular_clear_removes_its_audio` · `a_range_context_menu_can_clear_the_front_or_every_clip_layer` |
| DX-967 | Compare individual, superimposed and summed waveforms before committing a crossfade | `crossfade_preview_draws_project_samples_and_sums_after_the_curves` · `crossfade_dialog_switches_views_without_an_edit_and_cancel_keeps_the_selection` |
| DX-968 | Preserve an intersected fade while separating a clip | `separating_through_a_crossfade_keeps_both_sources_and_the_summed_transition` · `separate_preserves_the_source_aligned_fade_only_when_the_editing_preference_is_applied` |
| DX-969 | Edit a clip fade while its track displays automation | `automation_view_fade_handles_resize_and_reshape_without_editing_the_curve` |
| DX-970 | Apply a shared console coloration drive to audio tracks | `console_commands_store_sessions_settings_and_reject_invalid_updates_atomically` · `analog_saturation_menus_activate_processing_and_reveal_its_controls` · `console_drive_is_neutral_at_zero_and_gives_two_audio_tracks_distinct_harmonics` |
| DX-971 | Adjust tone independently of shared coloration drive | `console_commands_store_sessions_settings_and_reject_invalid_updates_atomically` · `console_tone_changes_the_upper_spectrum_without_changing_drive_or_inserts` |
| DX-972 | Place the coloration stage before or after a track's regular inserts | `moving_console_around_a_gain_insert_changes_only_the_selected_track` · `console_placement_saves_and_reopens_as_a_per_track_setting` · `console_placement_button_changes_only_its_audio_track` |
| DX-973 | Compare the mix with shared coloration bypassed while retaining track bypass choices | `console_global_bypass_restores_only_tracks_without_local_bypass` · `console_track_bypass_survives_global_bypass_and_edit_settings_reset` · `console_bypass_controls_show_global_and_track_states_independently` |
| DX-974 | See how strongly shared coloration is acting on tracks and across the mix | `saturation_activity_reflects_signal_strength_and_excludes_bypassed_tracks` · `meter_snapshot_tracks_saturation_for_the_latest_block` · `saturation_meters_expose_track_values_and_inactive_bypass_to_accessibility` |
| DX-975 | Identify which plugins can run on a dedicated DSP backend in the insert chooser | `insert_chooser_marks_only_backend_supported_effects_and_loads_the_requested_dsp_version` · `prospective_dsp_insert_checks_the_layout_after_replacing_the_insert` |
| DX-976 | See why a DSP insert is active or unavailable in the mixer | `tracking_dsp_propagates_to_related_returns_and_recovers_from_insert_capacity` · `tracking_dsp_mixer_insert_exposes_direct_inherited_and_capacity_reasons` |
| DX-977 | Identify sends and outputs deactivated by insufficient DSP resources | `tracking_dsp_routes_lose_and_recover_independent_send_and_output_allocations` · `tracking_dsp_send_and_output_controls_keep_destinations_and_explain_capacity` |
| DX-978 | Choose the automation mode that follows a completed Write pass | `automation_write_pass_switches_only_tracks_that_wrote` |
| DX-979 | Set how quickly a released fader returns to its underlying automation | `automation_touch_release_matches_the_old_curve_over_the_configured_time` |
| DX-980 | Exclude send levels from relative Trim recording while still trimming the main volume | `send_trim_preference_gates_only_the_send_ride` |
| DX-981 | Automatically arm newly added plugin controls for automation | `automation_auto_arm_applies_only_to_eligible_controls_in_new_inserts` |
| DX-982 | Identify read, write and externally controlled automation directly on plugin parameters | `a_midi_surface_parameter_reports_its_own_state_and_replays_recorded_gain` |
| DX-983 | Identify which automation lanes already contain data from their selectors | `automation_selector_marks_only_lanes_with_breakpoints` |
| DX-984 | Suspend all automation playback and writing without changing track modes | `automation_suspend_renders_the_static_mix_then_restores_its_curves` · `automation_suspend_blocks_pass_writes_and_resumes_without_bridging_the_gap` |
| DX-985 | Enable explanatory and full-value tooltips independently | `toolbar_function_tips_and_truncated_track_names_follow_independent_saved_preferences` |
| DX-986 | Choose English or localized automatic names independently of custom names | `automatic_track_names_follow_two_display_languages_and_keep_custom_unicode` |
| DX-987 | Tint each marker interval through to the next marker | `marker_lane_tint_starts_and_stops_at_its_own_visible_markers` |
| DX-988 | Automatically fit the pinned track area to its contents | `pinned_area_preference_fits_or_holds_size_without_moving_ordinary_scroll` |
| DX-989 | Optionally release input-only monitoring when disarming a stopped track | `disarm_can_release_only_the_stopped_tracks_input_monitor` |
| DX-990 | Silence stopped record-enabled tracks until explicit monitoring is engaged | `stopped_armed_audio_can_require_explicit_monitoring_without_muting_recording` · `stopped_monitoring_policy_leaves_the_saved_recording_equal_to_generated_input` |
| DX-991 | Indicate playback and live input using console-style monitoring labels | `console_monitor_indicator_tracks_input_mode_and_leaves_routing_alone` |
| DX-992 | Save a local, inspectable diagnostic archive | `saving_the_log_archive_preserves_source_names_contents_and_existing_files` |
| DX-993 | Automatically create a click track in a new session | `automatic_click_preference_applies_to_new_sessions_only` · `routed_click_obeys_its_output_bus_and_mute` |
| DX-994 | Prevent a second writer from overwriting an open session in synchronized storage | `synchronized_writer_protection_gives_a_second_client_a_separate_copy_and_releases_on_close` · `open_dialog_claims_synchronized_writer_marker_and_explains_second_client_save_as` |
| DX-995 | Fill the last control-surface bank using the available strips | `the_last_surface_bank_fills_from_the_end_only_when_asked` · `an_eight_strip_surface_backfills_its_last_bank_and_moves_only_those_tracks` · `an_eight_strip_surface_without_backfill_leaves_unassigned_strips_silent` |
| DX-996 | Optionally clear the selection range when opening a MIDI or Score Editor | `opening_musical_editors_can_collapse_the_edit_range_without_changing_clips` |
| DX-997 | Route live MIDI monitoring to the selected Instrument track without arming it | `stopped_midi_monitoring_can_follow_unarmed_instrument_selection` |
| DX-998 | Keep or remove unused session subfolders on close according to a preference | `close_removes_only_the_application_owned_empty_support_folder_when_asked` |
| DX-999 | Show a coarse waveform while full detail loads | `a_session_waveform_refines_in_place_while_the_edit_tools_stay_available` |
| DX-1000 | Optionally mute severe overrange bursts during playback | `playback_mutes_only_overrange_frames_when_peak_protection_is_enabled` |

## Open inventory

Each row stays open for a stated prerequisite; none is counted as verified above.

See [remaining native acceptance checks](native-acceptance.md) for the inputs needed to resume these checks and the result of the most recent Linux GPU probe.

- `DX-201` — [Writing native PTX with linked audio](ptx-interchange.md) passes Linux inspection. An authorized Pro Tools reference installation still needs to open the export and check its tracks and linked audio.
- `DX-202` — Hosting native AAX inserts needs the AAX SDK and signing tooling.
- `DX-424` — [ADM language-programme export](adm-language-programmes.md) has independent Linux EBU ADM renderer evidence. MPEG-H production-profile export and validation remain open.
- `DX-425` — [ADM language programmes](adm-language-programmes.md) can be inspected and selectively imported with editable beds and objects. This is not evidence for MPEG-H masters.
- `DX-426` — No supported Audio Vivid production renderer or delivery interface is available in this Linux workspace.
- `DX-790` — The [native GPU picture processor](picture-processing.md) selects a compute backend for planar preview conversion. Local software-fallback and Vulkan shader evidence do not replace the outstanding Linux hardware run.
- `DX-843` — [ADM authoring and rendering](adm-language-programmes.md) now preserve one shared bed and independently select two dialogue languages. The MPEG-H delivery backend and profile are still unverified.
