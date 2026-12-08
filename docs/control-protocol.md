# Control protocol

SoundCraft can be driven completely by other programs: scripts, test harnesses and AI agents.
Every menu item, button, mouse gesture and keystroke maps to a **command** (or to synthetic
input), and every command is reachable from:

| Surface | How |
|---|---|
| Desktop app control channel | `soundcraft --control <port>` (`0` = pick a free port; printed as `SOUNDCRAFT_CONTROL_PORT=…`) |
| CLI against a running app | `soundcraft-cli app --port <port> <method or command id> [JSON]` (see [cli.md](cli.md)) |
| Headless CLI | `soundcraft-cli run --demo --cmd 'mix.volume={"track":"Kick","db":-6}' --bounce out.wav` |
| MCP | `soundcraft-cli mcp`: the open window while the ArtCraft Launcher lets agents in, otherwise headless ([mcp.md](mcp.md)) |
| MCP (headless) | `soundcraft-cli mcp --headless [--demo]` |
| MCP (bridged to `--control`, deprecated) | `soundcraft-cli mcp --connect <port>` |

## The agents channel

While the ArtCraft Launcher's *Settings › AI agents* switch names SoundCraft, the window serves a
second control channel for agents (the shared Craft agents server): loopback only, on the Control
Port of *Preferences › AI Agents*, published in the settings folder as `agent-connection.json`. Each
connection signs in first with the challenge handshake (`auth.challenge` with a client nonce; the
window proves it holds the token in the settings folder, then the client sends its proof with
`auth`); requests are limited to 1 MiB. The methods are the ones below. Every request runs inside
the agent folders (see [mcp.md](mcp.md)); `agent.folders` returns them, and `ui.agent_settings` is
refused. `soundcraft-cli mcp` is the client; nothing else needs to speak it.

## Isolated automation profiles

Set `SOUNDCRAFT_CONFIG_DIR` to a fresh directory to isolate UI preferences, `Autosave`, `Presets`, and `logs`.
The nonempty value is used as the complete settings directory, even in portable mode (`portable.txt` beside the executable, which otherwise uses `SoundCraftData` next to it). Unset retains the normal platform paths;
an explicit empty value disables the settings directory instead of falling back to a personal profile. Save synthetic sessions to explicit scratch paths. Do not use `SOUNDCRAFT_NO_PREFS`
when testing preference persistence across restarts.

Run UI acceptance with `--no-audio`. This disables the output player; it does not disable recording
input opened by arm/monitor commands. An automated UI smoke run must never arm a track, enable input
monitoring, or start recording. Control input injects egui events; it does not establish operating-system
input delivery or screen-reader acceptance. Native screenshots use the presented viewport frame.

## Wire format

Newline-delimited JSON over TCP on `127.0.0.1`. One request per line, one reply per line:

```json
{"id": 1, "method": "engine.execute", "params": {"command": "track.new", "params": {"count": 2, "format": "Stereo"}}}
{"id": 1, "ok": true, "result": {"tracks": [12, 13]}}
```

Errors: `{"id": 1, "ok": false, "error": "bad parameters for `mix.volume`: no track named `Nope`"}`. A line that is not a JSON object with a string `method` gets one error reply, and the connection is closed.

## Methods

| Method | Params | What it does |
|---|---|---|
| `engine.execute` (alias `command`) | `{command, params}` | Run a command programmatically. **Never opens a dialog**; empty params use defaults or the current selection. |
| `engine.commands` | `{filter?}` | Every command: id, label, menu path, shortcut, params doc, enabled + reason. Includes UI-layer commands (`window.*`). |
| `engine.parity` | `{}` | Parity report against the incumbent's menu catalog. |
| `session.inspect` | `{detail?: "summary"|"full"}` | The document: tracks, clips (with times), inserts (+params when full), sends, routing, automation, markers, groups, busses, sources (`loaded` true when decoded audio is in the pool), selection, zoom (`samples_per_px`, `scroll`), transport, undo and redo labels (each null when there is no step). |
| `ui.inspect` | `{}` | UI state (`window`, panels, dialogs), window size, playing/position, audio device, MIDI inputs (`midi_inputs`: name, enabled, open; `midi_events`: messages received so far; `midi_events_dropped`: messages a full input queue dropped), and `edit_layout` (timeline rect and every track row's rect, for clicking). |
| `audio.health` | `{reset?: bool}` | How the realtime audio path keeps up since the output opened (or the last reset): `health` holds `callbacks`, `xruns` (underruns the device reported), `late_callbacks` (callbacks that overran their buffer period; not every one is audible, and the device may report the same overrun as an xrun) and `worst_load` (slowest callback as a share of its buffer period, to 0.001; 1.0 = it overran). Also `device`, `silent`, `sample_rate` and `buffer_frames` (`null`: the device default). The first blocks create plugins and may read late, so a stress run resets once playback is under way. `reset: true` returns the reading and counts afresh from it; no event falls between the two. |
| `video.presentation` | `{reset?: bool}` | Returns `missed_frames` from the Video window. Frames count once their playback interval ends without their picture having appeared in the preview. The count stays available after Stop and clears when playback starts, with **Reset missed frames**, or with **Clear All Clip Indicators**. Pass `reset: true` to clear the count and return zero. |
| `ui.set` | any `UiState` fields | e.g. `{"window": "Mix", "narrow_mix": true}`. |
| `ui.menu.list` | `{}` | Every catalog menu path and the command that implements it (or null). |
| `ui.menu.invoke` | `{path}` or `{id}` | Like clicking the menu item: may open its dialog (e.g. `"Track > New..."`). |
| `ui.click` | `{x, y, button?, count?, cmd?, shift?, alt?, ctrl?}` | Synthetic click (window points). The reply is sent only after a UI pass has applied the press/release. |
| `ui.drag` | `{x, y, to_x, to_y, steps?}` | Synthetic drag with the primary button. |
| `ui.scroll` | `{x, y, dx?, dy?, unit?: "point"\|"line", steps?, cmd?, shift?, alt?, ctrl?}` | A two-finger trackpad swipe over `(x, y)`: `dx`/`dy` points spread over `steps` frames (default 8). Positive values move the content right/down (natural scrolling). `unit: "line"` sends mouse-wheel notches instead. With `cmd` it zooms; with `shift` it scrolls sideways. Point scrolling is trackpad-like: egui 0.37 scroll areas may rubber-band at an edge and spring back after the gesture, so a script that needs an exact final offset should use `unit: "line"` or drive the target with a command. |
| `ui.zoom` | `{x, y, factor, steps?}` | A trackpad pinch around `(x, y)`: `factor` > 1 spreads the fingers (zooms in). |
| `ui.move` | `{x, y}` | Move the pointer. |
| `ui.key` | `{key, cmd?, shift?, alt?, ctrl?}` | Key press (`Space`, `Enter`, `A`, `F7`, `=`…). |
| `ui.text` | `{text}` | Type text into the focused field. At most 64 KiB of UTF-8 text per request. |
| `ui.screenshot` | `{path?}` | PNG of the window (base64 in `png_base64` when no path). Exactly one reply per request. A request is bound to the window geometry, focus state and open session it was admitted for. A geometry or DPI change is retried within its 8 s deadline, then fails `screenshot stale`; a change of focused window or of the open document cancels it (`screenshot canceled: focus changed` / `... the session changed`) because those pixels must not be reported as a capture of the new state. It can also fail `screenshot queue full` (8 pending, 4 in flight), `screenshot too large` (64 MiB per image, 192 MiB aggregate **encoding peak**), `screenshot path longer than 4096 bytes`, or `screenshot unavailable: the window has no capturable size yet` (a first request before any window geometry is known, e.g. minimised before the first paint). Each request reserves its own worst-case encode peak — the captured RGBA image plus the raw copy, PNG buffer and base64 text built during encoding — so several small captures cannot retain or encode full-size images past the aggregate. The callback never writes a file: encoding and writing happen after collection, and a result arriving after the deadline returns `screenshot timed out` without creating the file. A native hidden/minimised window is asked for an explicit paint; browser hidden tabs cannot paint on request and time out. |
| `app.quit` | `{}` | Quit. |
| `agent.folders` | `{}` | The folders an agent request may open (`read_folder`) and save (`write_folder`) files in; on `--control`, `unrestricted: true`. |
| `engine.execute {command: "ui.agent_settings"}` | `{controlPort?, readRoot?, writeRoot?, whenAppClosed?}` | The agent settings of Preferences › AI Agents and where the agents channel stands; with params, saves them. Refused for agents. |

Scripted input (`ui.click`, `ui.drag`, `ui.scroll`, `ui.zoom`, `ui.key`, `ui.text`, `ui.move`) queues at most 4096 waiting events; a request that would exceed that bound fails with `synthetic input queue full` instead of growing the queue. A gesture's reply is delivered only after a UI pass has applied all of its events. Requests that follow it on the same connection (inspect, engine commands, screenshots) are therefore ordered after the gesture; requests already queued behind an undelivered gesture wait as well. If no UI pass can deliver the gesture within 15 s, it is canceled with `synthetic input was not delivered` and the request chain continues. Scripted input is automation, not a clipboard action: copy/selection commands it triggers are not published to the OS clipboard or PRIMARY selection.

## Positions and references

In Playback Engine, **External timecode span** sets the earliest and latest MIDI Timecode labels the online transport accepts. Bounds are inclusive. If the earliest label is later than the latest label, the allowed span crosses midnight. Outside the span, the incoming position leaves the playhead in place. Set `setup.external_timecode_span` with `start` and `end` timecode labels. Pass both as `null` to clear the span.

Set **Stable timecode before play (frames)** in Playback Engine or use `setup.midi_timecode_stability` with `frames`. A value of zero starts online playback on the first valid reference. Any higher value waits for consecutive moving quarter-frame labels. A discontinuity, a rate or device change, a full-frame locate, or a gap longer than two reference frames restarts acquisition. Quarter-frame messages deliver a complete label every two frames.

In **Session Setup**, choose **Feet+Frames rate** independently of **Timecode Rate**. The film counter, Feet+Frames ruler, and Spot fields use the selected film rate. Pass `feet_frames_rate:24` or `feet_frames_rate:23.976` to `setup.session`, or pass `null` to follow the session timecode rate. Positions can be addressed with `feet_frames:120+08`.

In **Playback Engine**, expand **Timecode freewheel** to keep playback running through gaps in a moving MIDI Timecode reference. The allowance starts after the normal two-frame address interval. Set the gap to zero to turn it off. After the allowance, playback can stop or continue with Transport Online switched off.

```sh
soundcraft-cli app --port $P setup.midi_timecode_freewheel '{"frames":8,"on_loss":"stop"}'
```

With **Auto-Spot Clips** enabled, spotting a clip uses the last stopped position reported by the MIDI Timecode input, even with local transport offline. Choose the input with `setup.midi_timecode_input` and enable the option with `options.auto_spot_clips`. A moving timecode reference or unavailable stopped position opens the Spot dialog.

- Tracks: id (number) or name (`"Kick"`).
- Clips: id (from `session.inspect`).
- Positions: samples (`96000`), seconds (`{"seconds": 2.5}`), or a time string in any timebase,
  optionally prefixed: `"bars_beats:5|1|000"`, `"min_secs:0:12.500"`, `"timecode:00:00:10:00"`,
  `"samples:48000"`.
- Ranges: `start` + `end` (or `start` + `length`); omitted = the current edit selection.

With the Zoom tool active, Shift-drag from the desired origin. Horizontal movement scales time around that screen position. Vertical movement scales waveform height. The dominant direction at the start of a drag chooses the scale, and Escape restores the initial zoom. To set a scale with a fixed origin programmatically, pass an `anchor` position and its X coordinate within the timeline to `view.zoom_set`.

Choose **View > Zoom Once** or press Shift+F5, then drag an Edit lane or ruler to fit a range. The previously selected tool resumes after the gesture. Automation can arm or cancel the gesture with `view.zoom_once` and a Boolean `value`.

**Edit > Nudge Clip Edge** extends or shortens the chosen edge of an audio clip by the toolbar Nudge Value. The opposite edge and audio alignment stay fixed. A trim stops at available source audio or a neighboring clip. Use `edit.nudge_clip_start_earlier`, `edit.nudge_clip_start_later`, `edit.nudge_clip_end_earlier`, or `edit.nudge_clip_end_later` with optional `clip`, `clips`, `count`, and `next` parameters.

Select an audio range and choose **Clip > Capture...** to name it. The range becomes an independent entry in the Clip List. Drag that entry to an audio track or use its **Place on Selected Track** and **Place on New Track** actions. In automation, `clip.capture` returns the saved IDs. `clip.place_captured` takes a `capture` ID and optional `track` and `at` arguments.

Named window configurations are stored with a saved session. In **Window > Configurations**, choose **Import from Session…** and select a configuration from the donor project. The import adds the layout to your list without opening the donor project. Automation can run `window.config_import` with `path` and `name`, then pass the returned `index` to `window.config_recall`.

Use **Main picture track** in the Video window or run `video.main_track` with a track ID or name. Choose **Automatic** or pass `{"track":null}` to follow the topmost active video track with a clip at the playhead. On a video lane, choose **Frames** or **Blocks** in the track view selector. Automation can switch these with `track.view` using `"waveform"` or `"blocks"`.

**Keep Video on top** places the Video window above ordinary editor panels in the same application window. The matching `ui.set` field is `video_always_on_top`. In **Video Universe**, drag across scenes to select their timeline range or enter exact sample positions in the range fields. Automation uses `edit.select_timeline` with `start` and `end`. The range follows the session's Link Timeline and Edit Selection setting.

Double-click a picture clip in **Video Universe** to fit it to the Edit timeline. To fit several picture clips, select their range and choose **Fit Picture to Edit**. Automation can fit known bounds with `view.zoom_to_range` using `start`, `end` and the Edit timeline's `width_px`.

In the Video window, **Picture scaling** offers **Fit** to keep the picture's aspect ratio and **Stretch** to fill the viewport. Automation can set `video_stretch_picture` through `ui.set`.

Enable **Timecode burn-in** in the Video window, then open **Timecode appearance** to choose its position, size, foreground and opacity. The app saves these settings with its other window preferences. To set them from automation, pass `video_burn_in` and `video_timecode_style` to `ui.set`, for example `{"video_burn_in":true,"video_timecode_style":{"position":"top_left","size":"small","foreground":"amber","opacity_percent":65}}`.

Picture-only Edit selections, cut, copy, and regular paste align to movie frames when the picture is available. Within a clip, these edits use the source presentation timestamps. In gaps, they use the movie's nominal rate. Audio-only selections and pastes retain sample precision. To paste audio and picture together, select a matching destination for each copied lane. Paste moves the entire edit by the same correction and reports the audio shift in samples. The `edit.paste` result includes `frame_alignment` with `requested_at`, `at`, `shift_samples`, and `audio_shift_samples`.

## Examples

```sh
P=$(soundcraft --demo --control 0 | sed -n 's/SOUNDCRAFT_CONTROL_PORT=//p')   # or read stderr
soundcraft-cli app --port $P mix.solo '{"track":"Bass"}'
soundcraft-cli app --port $P transport.play
soundcraft-cli app --port $P ui.screenshot '{"path":"/tmp/shot.png"}'
soundcraft-cli app --port $P ui.menu.invoke '{"path":"Track > New..."}'
```

In **File › Import › Video**, choose an existing **Destination video track** and clear **Include movie audio** to place only the picture. The control channel supports the same settings.

```sh
soundcraft-cli app --port $P file.import_video '{"path":"/media/picture.mov","track":"Picture Alternate","at":48000,"import_audio":false}'
```

The `track` parameter accepts a track ID or name. An explicit destination must have room at the chosen position. Omit `track` for automatic placement. Movie audio is imported by default.

Select several movies in **Browse…** to see their import order and enter a gap in seconds. Use **Move earlier** or **Move later** to change the order. The first picture starts at the requested position and each later picture starts after the previous one plus the gap. Automatic placement uses an empty picture lane or creates one for the whole batch. The whole import is one undo step.

```sh
soundcraft-cli app --port $P file.import_video '{"paths":["/media/scene-03.mov","/media/scene-01.mov"],"at":48000,"gap":{"seconds":1},"import_audio":false}'
```

For one movie, turn on **Use embedded movie timecode** to place its picture start using the source timecode track and the project timecode origin. A missing or ambiguous track or a timecode outside the project timeline stops the import. Enter a **Timeline position** for explicit placement.

```sh
soundcraft-cli app --port $P file.import_video '{"path":"/media/picture.mov","movie_timecode":true}'
```

Choose a specific **Destination video track** and turn on **Replace active picture playlist** to load a new picture cut. This picture-only import keeps the destination's alternate playlists. Undo restores the previous active cut in one step.

```sh
soundcraft-cli app --port $P file.import_video '{"path":"/media/new-cut.mov","track":"Picture Alternate","replace_playlist":true}'
```

Turn on **Match imported picture rate** in the Video window to use the first registered movie's nominal rate for later picture imports. If the project has no movies yet, the first successful picture import sets the rate. Timecode numbering stays independent.

```sh
soundcraft-cli app --port $P video.import_rate '{"match":true}'
```

Choose a **Picture raster** in the Video window to use a fixed square-pixel canvas in the viewer and rendered movie delivery. Source pictures are fitted into the canvas with black bars where their aspect ratio differs. Choose **Automatic** to use source dimensions and enable compressed picture passthrough.

```sh
soundcraft-cli app --port $P video.picture_raster '{"size":[1280,720]}'
```

Choose a **Picture pull** in the Video window to run picture monitoring at a standard pull rate while keeping audio and edit positions on the project clock. The pull applies to elapsed time from the clip's sync-adjusted start and preserves a trimmed clip's source offset. Movie exports use the edit's original timing.

```sh
soundcraft-cli app --port $P video.picture_pull '{"rate":"down_0_1"}'
```

Set **Viewing color space** in the Video window to encode its decoded SDR preview as **sRGB** or **Display P3**. Use Display P3 with a display configured for that profile. This choice affects the Video window; movie delivery uses its own color settings.

```sh
soundcraft-cli app --port $P video.viewer_color_space '{"space":"display_p3"}'
```

In the **Big Counter**, choose a **Secondary timecode rate** to show the session timecode and a second rate together. Both readouts use the same project sample and timecode origin.

```sh
soundcraft-cli app --port $P view.secondary_timecode '{"rate":"29.97 Drop","at":{"seconds":61.5}}'
```

Set **Picture quality** to **Draft** in the Video window to convert fewer pixels per frame. Draft uses the same source frame at half width and half height before any fixed output raster is applied. **Full** is the default.

```sh
soundcraft-cli app --port $P video.preview_quality '{"quality":"draft"}'
```

With the Video window open, set **Picture start buffer (frames)** to prepare the requested number of pictures at the local Play position before audio begins. A value of zero starts playback immediately. This setting uses the normal picture preview quality and the existing timeline and audio start position.

```sh
soundcraft-cli app --port $P video.start_buffer '{"frames":6}'
```

To reuse an imported movie, drag its **(picture)** file row from the Clip List to a Video track. With a Video track selected, the row also offers **Place Picture at Edit Selection**. Either action creates a clip that refers to the original picture source.

```sh
soundcraft-cli app --port $P video.place_source '{"source":14,"track":"Picture Alternate","at":96000}'
```

To extract audio later, use **Extract Movie Audio at Clip** in the picture clip's context menu or the Clip List. The new audio clip starts at the picture's current timeline position and uses its current source offset and duration. `video.extract_audio` accepts a `clip` ID and an optional destination audio `track`. The destination must have room for the extracted clip.

**File › Bounce Movie** renders the main picture track and main mix to a MOV with Motion JPEG picture. Choose **PCM (16-bit)** or **AAC** under **Movie audio codec**. Both use the same picture and audio range. The bounce aligns the Edit selection to whole session frames. With an insertion point, it uses the full picture range. **Include timecode track** writes the session's timecode rate and first delivery frame to a separate movie track. The desktop dialog uses the same progress and cancellation controls as Bounce Mix.

```sh
soundcraft-cli app --port $P file.bounce_movie '{"path":"/media/Delivery.mov","start":6000,"end":18000,"timecode":true,"audio":"aac"}'
```

The result includes the delivered range, picture frame count, audio codec and sample count, and first timecode frame. AAC uses the session sample rate and supports standard AAC rates through 96 kHz. Pass `replace:true` to replace an existing delivery.

Clear **Include picture** to export an audio-only MOV. The requested endpoints stay sample-accurate when picture is disabled. With an insertion point, the audio-only bounce uses the full session range. The matching parameter is `picture:false`.

Choose the main mix or a bus for each **Audio mix**. Use **Add audio mix** and the ordering buttons to write up to sixteen separately named streams in that order. All streams use the same interval and audio codec. Automation can pass `sources` as an ordered array of bus names, bus IDs or `"main"`. The `source` parameter still selects one mix. The result's `audio_samples` applies to each of its `audio_streams`.

Enable **Use source picture packets** (`source_picture:true`) to keep eligible compressed H.264, ProRes or Motion JPEG from a MOV or MP4. Select the entire untrimmed clip on session frame boundaries. The source must use the session frame rate, present frames in decode order, and start on a keyframe. SoundCraft reports any incompatibility before publishing a file.

Enable **Burn timecode into picture** (`burn_timecode:true`) to draw the session timecode on each rendered video frame. **Include timecode track** independently adds the separate movie track. Clear **Use source picture packets** to enable burn-in.

For rendered picture, **Picture codec** selects Motion JPEG or H.264 (`picture_codec:"mjpeg"` or `"h264"`). H.264 supports **Constant quality** and **Target bitrate**. Omit `picture_bitrate` for constant quality or pass a target from 64 to 100,000 kbit/s, for example `picture_bitrate:8000`.

For H.264, **Video color space** sets the Rec.709 SDR encoding and sample range. Choose **Rec.709 limited range** for standard video levels or **Rec.709 full range** for 0–255 luma. The matching `color_space` values are `rec709_limited` and `rec709_full`. SoundCraft converts the rendered RGB to the selected range and writes that range into both picture and container metadata. Other color spaces, including HDR delivery, produce an error.

Offscreen (no window): `cargo run -p soundcraft-ui-egui --example ui_shot -- out.png script.jsonl`,
where each script line is a request (`{"method": …, "params": …}`), `{"shot": "path.png"}` or
`{"steps": n}`. Use `--system-theme light|dark|none` to supply the initial OS appearance, and
script events such as `{"system_theme": "dark"}` to change it on subsequent frames.

Appearance defaults to Dark. `ui.theme {"mode":"system"}` follows the appearance supplied by
the native or web integration at launch and on later frames, while the saved choice stays System.
When the integration cannot report an appearance, as on Linux, System reads the desktop's
settings portal (`org.freedesktop.appearance` `color-scheme`) and follows its changes; without
a portal answer it uses Dark. Manual Light and Dark stay fixed when the OS appearance changes.
An offscreen render without `--system-theme` supplies no OS appearance and therefore resolves
System to Dark, or on Linux to the desktop's portal setting when one is available.

`view.scroll_into_view {"track":"Bass"}` (a track id or name; without it, the first selected
track) brings the track to the top of the Edit window and the left of the Mix window, the same as
Scroll Into View in the track name menu. A window not on screen catches up when it is next shown.

## Panel docking

Tracks and Groups, Clips, MIDI Editor, Memory Locations, and Undo History use movable panels. Commands target the active Edit or Mix view; floating panels stay inside the current viewport. Edit and Mix retain separate arrangements; Clips and MIDI Editor belong to Edit. Transport, plug-in, and specialist utility windows retain their existing hosts. The document/session view is protected.

The Edit window starts with Tracks and Groups in a 168-point column in a dock at the left edge, Clips in a 230-point column in a dock at the right edge, and the MIDI Editor under the session view between them. Both docks run the window's full height. Mix starts with Tracks and Groups docked at its left edge. Memory Locations and Undo History float. A dock column stacks tab groups top to bottom: a panel dropped on a group's middle joins it as a tab, on its upper or lower third stacks a new group above or below it, and at a column's edge makes a new column. A panel dropped at an empty window edge makes a dock there. Layouts, active tabs, panel visibility, and floating rectangles are saved with the app's existing UI preferences. These operations do not edit document contents.

Panel IDs: `tracks`, `clips`, `midi`, `memory`, `history`. The protected center is `canvas`.

`ui.dock` accepts `operation` and `panel`. Operations are `open`, `close`, `activate`, `float` (with finite positive `rect: [x, y, width, height]`), or `move` (with `target` and `zone: tab|center|left|right|top|bottom|above|below`; PascalCase names such as `Left` also parse). `open` and `activate` show a hidden panel at its saved location and bring a visible panel to the front. A panel with no saved location, or whose saved anchor cannot be restored, opens at its default place: Tracks and Groups and Clips join their dock's first group, or make that dock again at its default width when it is gone; the MIDI Editor opens under the session view; Memory Locations and Undo History float at their default rectangles. Center and `tab` group with the target; side zones split beside it; `above` and `below` stack the panel in a new group above or below a floating target's group. `ui.dock.reset` restores the default arrangement. Invalid moves return an error without changing the layout.

Invoke these UI commands through `engine.execute`, for example `{"command":"ui.dock","params":{"operation":"float","panel":"tracks","rect":[100,100,320,440]}}`.

Advanced `ui.dock` operations use the same validated transaction as pointer gestures:
`moveFloating` updates `rect`, `resizeSplit` accepts a boolean child `path` and
`size` (`{"Ratio":0.5}`, `{"FixedFirst":280}`, or `{"FixedSecond":280}`),
`setStackOpen` takes `open`, and `resizeStack` takes a point `height` or null.
A center `move` can include `before` (panel ID or null to append) for tab order.
The equivalent `{"action": ...}` form accepts a serialized shared docking action;
this is also the form emitted by the renderer. Protected-canvas and app-specific panel
rules apply equally to both forms.

The saved UI preferences and window configurations carry `docking_version`. Settings with no
version, or an older one, hold the split-frame layouts of earlier releases: they load with the
default Edit and Mix layouts and keep every other setting.

## Track edit-list timestamps

`file.export_session_text` accepts `timecode_subframes: true` for exact timecode in the track edit list, and `include_user_timestamps: true` to append a `USER TIMESTAMP` column. A blank user timestamp marks an unstamped clip. `clip.set_user_timestamp` takes the numeric audio source ID as `source` and an absolute timecode position in session-rate samples as `timestamp`. Pass `null` to clear. For a trimmed clip the report adds the clip’s source offset to this timestamp.

To parse the tab-separated track rows, read `SAMPLE RATE` and `TIMECODE FORMAT` from the report header. With subframes enabled, split each position as `HH:MM:SS:FF.ss+N` (drop frame uses `;` before `FF`). Decode the signed SMPTE portion to its frame count, applying drop-frame numbering according to the reported rate. With frame rate expressed as the rational `rate_num/rate_den`, compute the sample position as:

```text
ceil((frame_count * 100 + ss) * sample_rate * rate_den / (100 * rate_num)) + N
```

The two digits `ss` count hundredths from the start of the decoded frame and `N` is the remaining whole samples. Subtract the reported `TIMECODE START SAMPLES` from the decoded `START TIME` and `END TIME` to get positions relative to session sample zero. `DURATION` has a zero origin. `USER TIMESTAMP` is absolute and uses signed decimal samples when subframes are disabled.

## AAF translation reports

`file.preview_aaf` and `file.import_aaf` return a `translation_report` object. Pass it as `report` to `file.export_aaf_report` with a new `path` to save it as JSON. The command preserves existing files.

Each entry in `skipped_edits` includes the donor track name and zero-based index, the media path and the reason. `start_sample` is inclusive and `end_sample` is exclusive at the reported `sample_rate`. An analysis report measures intervals from the composition start. An import report lists skipped edits only on selected tracks and measures intervals from the destination session start after the requested time mapping and offset.

## Field recorder channel matching

`clip.field_recorder_matches` takes a guide clip ID in `clip`, or uses the single selected clip. It lists imported recordings with the same iXML scene and take whose original BWF reference covers the entire guide edit. Each result provides the synchronized source offset and available one-based channel indexes. Channel names come from the interleave order in iXML.

Pass an offered recording ID as `source` and its channel index as `channel` to `clip.replace_field_recorder_channel`. The replacement leaves the guide's timeline boundaries and clip settings in place and uses the original recording clocks to align the audio. Multi-channel recordings contribute a managed mono source containing the whole selected channel, with handles available for later edits.

To expand guide clips to new microphone tracks, call `clip.expand_field_recorder` with `clips` or select the guide edits first. A unique recording match is selected automatically. Pass `recordings: [{clip, source}]` to choose between eligible recordings for a guide clip. Named microphones stay on the same track across takes when the interleave order changes. Each microphone gets its own track per guide track, and an unavailable microphone leaves a gap at that edit. The original guide tracks stay intact and the expansion has one undo step.


### MIDI control surface

Use `setup.midi_surface` with a MIDI input port name in `source` and a MIDI `channel`
from 1 to 16. Set `source` to `null` to detach it. Setup › MIDI › MIDI Control Surface
offers the same settings.

| Message on the selected port and channel | Action |
| --- | --- |
| Control Change 16–23 | Move the first eight faders in session track order. Values 0–127 follow the mixer fader scale. |
| Control Change 24–31 | Move assigned built-in plug-in controls. Values 0–127 follow the parameter taper. |
| Note On 60 with nonzero velocity | Play |
| Note On 61 with nonzero velocity | Stop |

Mapped messages are consumed by the control surface. The other messages still follow
the session's regular MIDI input routing. Read levels with `session.inspect` and read
transport state with `engine.execute` and `transport.status`.

Use `setup.midi_surface_parameter` with a control number in `cc` and a `binding` object
containing `track`, `slot` and `param`. Omit `binding` to read the assignment or pass
`null` to clear it. The plug-in window identifies controls assigned to the connected
surface alongside their read or write status. An armed control records received values
through the ordinary automation writer during playback.

### Addressed MIDI Machine Control output

Playback Engine lists the machine-control destination independently of the incoming device. Choose a MIDI output and a device ID from 0 to 126, then use **Send MMC Play** or **Send MMC Stop**. The selected device receives a Universal Real-Time MIDI message. Sending a command leaves the local transport in its current state.

Use `setup.midi_machine_control_output` with `destination` and `device_id` for the session setup, then send `transport.mmc_send` with action `play` or `stop`.

### Renderer status connection

The desktop Renderer opens a TCP connection to the endpoint selected in the window. Each request
and response is a UTF-8 JSON object followed by a newline. A response can contain up to 8,192 bytes,
including its newline.

The desktop sends `{"type":"hello","version":1}`. A compatible renderer responds with
`{"type":"renderer","version":1}`. While the connection is active, the desktop sends
`{"type":"ping"}` and expects `{"type":"pong"}`. If a response times out or the connection ends,
the Renderer shows the loss and offers to reconnect. Input addresses belong to the session
and remain available after reconnecting.

A renderer may include a `sample_rates` array of supported sample rates in Hz and a
`timecode_rates` array of objects containing `numerator`, `denominator`, and
`drop_frame`. The desktop compares the exact fractional timecode rate and its drop-frame
numbering. An omitted or empty array leaves that rate unspecified. An incompatibility is
shown in the Renderer and has no effect on editing the session.

The renderer can announce an `inputs` array in its hello response. Each entry has an integer
`address`, a `name`, and a channel `format` such as `7.1.2`, `Mono`, or `Stereo`. Address
zero is the bed. Positive addresses are objects. **Import Renderer Inputs** registers these
paths in the session. A conflicting name or address is reported while independent inputs
are imported. A matching input can be imported again without creating another path.

While playback runs, **Record Renderer Motion** records addressed positions announced in
a pong response. An optional `positions` array contains entries with integer `address`
and `sample` fields and a `position` array holding left–right, front–back, and height.
The sample index is relative to the project timeline. The first two coordinates range
from −1 to 1 and height ranges from 0 to 1. Each writable track lane receives ordinary
automation breakpoints at the announced times.

Several tracks can feed a single renderer object when **Share Object Audio** is selected.
The object receives the summed audio. Its metadata controller receives position updates
and supplies the displayed coordinates. **Make Metadata Controller** transfers this role
without changing either track’s audio assignment.
