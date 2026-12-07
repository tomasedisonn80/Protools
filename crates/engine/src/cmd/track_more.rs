//! More Track menu commands: Convert Aux to Routing Folder, Extract MIDI, track presets, insert /
//! send bypass subsets, MIDI real-time properties, trim/VCA coalescing and target playlists.
use super::{CommandSpec, always, bad, has_selection, has_tracks, range_param, str_param, track_param, tracks_param, tracks_required};

use super::more_util::{activate_playlist, target_playlist, track_key};
use crate::{Engine, EngineError, Result, cmd};
use serde_json::{Value, json};
use soundcraft_dsp::Category;
use soundcraft_model::{AutoParam, AutomationLane, ChannelFormat, Clip, ClipContent, FileFormat, Insert, Route, Session, Track, TrackId, TrackKind};
use soundcraft_time::{SampleRate, Samples, TempoMap};
use std::path::Path;

mod folder_preset;
mod playlist_assignment;
mod playlist_match;
mod playlist_transfer;
mod preset_receiver;
mod preset_sends;
mod recall;
mod vca_range;
pub use playlist_assignment::playlist_assignment_compatible;
pub use playlist_match::matching_playlist_takes;
pub use recall::PresetRecall;

pub use soundcraft_model::volume_trim_param as trim_param;

const PRESET_FORMAT: &str = crate::io::TRACK_PRESET_FORMAT;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "track.playlist_replace_with_match",
            "Replace with Matching Alternate Take",
            [],
            None,
            "{clip: active clip ID, take: matching alternate clip ID}",
            has_tracks,
            playlist_match::replace
        ),
        cmd!(
            "track.split_matching_takes",
            "Split Matching Takes",
            ["Clip"],
            None,
            "{clips?, at?} — split the selected active clips and every alternate take covering the same insertion",
            has_selection,
            playlist_match::split_matching
        ),
        cmd!(
            "track.expand_matching_takes",
            "Expand Matching Takes",
            ["Clip"],
            None,
            "{clip?} — copy every alternate take that covers the selected clip into aligned playlists as one undo step",
            has_selection,
            playlist_match::expand_matches
        ),
        cmd!(
            "track.object",
            "Object / Bed",
            [],
            None,
            "{tracks?, object?: bool} — routes the tracks as immersive objects (true) or to the bed; toggles when `object` is omitted",
            has_selection,
            |e, p| {
                let tracks = tracks_required(e, "track.object", p)?;
                let want = p.get("object").and_then(Value::as_bool);
                let s = e.session_mut();
                let mut out = Vec::new();
                for t in tracks {
                    let key = format!("object.{}", t.0);
                    let on = want.unwrap_or(!s.edit.flag(&key));
                    s.edit.set_flag(&key, on);
                    out.push(json!({"track": t.0, "object": on}));
                }
                Ok(json!({"tracks": out}))
            }
        ),
        cmd!(
            "track.convert_aux_to_folder",
            "Convert Aux to Routing Folder",
            ["Track"],
            None,
            "{tracks?} — aux inputs become routing folders; tracks feeding their input bus become members",
            has_selection,
            convert_aux
        ),
        cmd!(
            "track.extract_midi",
            "Extract MIDI to New Track",
            ["Track"],
            None,
            "{tracks?} — copies the MIDI clips of each MIDI/instrument track to a new MIDI track",
            has_selection,
            extract_midi
        ),
        cmd!(noundo "track.save_preset", "Save Track Preset...", ["Track"], None, "{path, track?, include_members?: bool, tags?: [string], media?: {start?, end?}, recall?: {mixer?, inserts?, sends?, instrument?, automation?, comments?}} — only enabled fields in `recall` apply by default; `media` embeds clips from that range", has_selection, save_preset),
        cmd!(
            "track.load_preset",
            "Load Track Preset...",
            ["Track"],
            None,
            "{path, tracks?, at?: timeline position, recall?: {mixer?, inserts?, sends?, instrument?, automation?, comments?}} — optionally override the preset's recall choices",
            always,
            load_preset
        ),
        cmd!(
            "track.recall_preset_inserts",
            "Recall Inserts from Track Preset...",
            [],
            None,
            "{path, track} — replace only the existing track's insert chain from a single-track preset",
            has_selection,
            |e, p| recall_preset_component(e, p, RECALL_INSERTS, PresetRecall { inserts: true, ..PresetRecall::default() })
        ),
        cmd!(
            "track.recall_preset_sends",
            "Recall Sends from Track Preset...",
            [],
            None,
            "{path, track} — replace sends on an existing track, with destinations resolved in the open session",
            has_selection,
            |e, p| recall_preset_component(e, p, RECALL_SENDS, PresetRecall { sends: true, ..PresetRecall::default() })
        ),
        cmd!(
            "track.import_presets",
            "Import Track Presets...",
            ["Track"],
            None,
            "{paths: [preset paths], at?: timeline position} — imports files in order as new tracks in a single undoable operation",
            always,
            import_presets
        ),
        cmd!(
            "track.preset_receiver",
            "Create Aux from Preset...",
            [],
            None,
            "{path, track?} — inserts an Aux preset between a source track and its current output",
            has_selection,
            preset_receiver::create
        ),
        cmd!(
            "track.bypass_inserts_ae",
            "Inserts A-E",
            ["Track", "Bypass Inserts"],
            Some("Shift+2"),
            "{tracks?, bypass?: bool}",
            has_selection,
            |e, p| bypass_where(e, p, |i, _| i < 5)
        ),
        cmd!(
            "track.bypass_inserts_fj",
            "Inserts F-J",
            ["Track", "Bypass Inserts"],
            Some("Shift+3"),
            "{tracks?, bypass?: bool}",
            has_selection,
            |e, p| bypass_where(e, p, |i, _| (5..10).contains(&i))
        ),
        cmd!(
            "track.bypass_eq",
            "EQ",
            ["Track", "Bypass Inserts"],
            Some("Shift+E"),
            "{tracks?, bypass?: bool} — EQ plug-ins only",
            has_selection,
            |e, p| bypass_where(e, p, |_, c| c == Some(Category::Eq))
        ),
        cmd!("track.bypass_dynamics", "Dynamics", ["Track", "Bypass Inserts"], Some("Shift+C"), "{tracks?, bypass?: bool}", has_selection, |e, p| {
            bypass_where(e, p, |_, c| c == Some(Category::Dynamics))
        }),
        cmd!("track.bypass_reverb", "Reverb", ["Track", "Bypass Inserts"], Some("Shift+V"), "{tracks?, bypass?: bool}", has_selection, |e, p| {
            bypass_where(e, p, |_, c| c == Some(Category::Reverb))
        }),
        cmd!("track.bypass_delay", "Delay", ["Track", "Bypass Inserts"], Some("Shift+D"), "{tracks?, bypass?: bool}", has_selection, |e, p| {
            bypass_where(e, p, |_, c| c == Some(Category::Delay))
        }),
        cmd!(
            "track.bypass_modulation",
            "Modulation",
            ["Track", "Bypass Inserts"],
            Some("Shift+W"),
            "{tracks?, bypass?: bool}",
            has_selection,
            |e, p| bypass_where(e, p, |_, c| c == Some(Category::Modulation))
        ),
        cmd!(
            "track.mute_sends_ae",
            "Sends A-E",
            ["Track", "Mute Sends"],
            Some("Shift+4"),
            "{tracks?, mute?: bool} (toggles when omitted)",
            has_selection,
            |e, p| mute_sends_where(e, p, 0, 5)
        ),
        cmd!(
            "track.mute_sends_fj",
            "Sends F-J",
            ["Track", "Mute Sends"],
            Some("Shift+5"),
            "{tracks?, mute?: bool} (toggles when omitted)",
            has_selection,
            |e, p| mute_sends_where(e, p, 5, 10)
        ),
        cmd!(
            "track.write_midi_rtp",
            "Write MIDI Real-Time Properties",
            ["Track"],
            None,
            "{tracks?} — writes the track's real-time properties (velocity, transpose, duration, delay) into its notes and resets them",
            has_selection,
            write_rtp
        ),
        cmd!(
            "track.trim_automation_write",
            "Write Trim Automation",
            [],
            None,
            "{tracks?, start?, end?, db} — writes a relative volume trim (dB) over a range",
            has_selection,
            trim_write
        ),
        cmd!(
            "track.coalesce_trim",
            "Coalesce Trim Automation",
            ["Track"],
            None,
            "{tracks?} — adds main and send trim offsets to their respective automation lanes",
            has_selection,
            coalesce_trim
        ),
        cmd!(
            "track.coalesce_vca_range",
            "Coalesce VCA in Selection",
            ["Track"],
            None,
            "{tracks?, start?, end?} — commits VCA gain and mute in the selected time range",
            has_selection,
            vca_range::coalesce
        ),
        cmd!(
            "track.coalesce_vca",
            "Coalesce VCA Controller Automation",
            ["Track"],
            None,
            "{tracks?} — for selected VCA masters: folds VCA level/automation into every member's volume automation, then resets the VCA",
            has_tracks,
            coalesce_vca
        ),
        cmd!(
            "track.designate_target_playlist",
            "Designate as Target Playlist",
            ["Track"],
            Some("Cmd+Shift+Right"),
            "{tracks?, index?} — the active playlist (or `index`) becomes the target for Copy/Move Selection to",
            has_selection,
            designate_target
        ),
        cmd!(
            "track.playlist_move_clip",
            "Move Clip Between Alternate Playlists",
            [],
            None,
            "{track, playlist, clip, to_track, to_playlist, at?} — move one clip between alternate lanes",
            has_tracks,
            playlist_transfer::move_clip
        ),
        cmd!(
            "track.playlist_assign",
            "Assign Alternate Playlist",
            [],
            None,
            "{track: receiving track, from_track, playlist: inactive source index} — transfer and activate the original playlist",
            has_tracks,
            playlist_assignment::assign
        ),
        cmd!(
            "track.playlist_rename",
            "Rename Alternate Playlist",
            [],
            None,
            "{track, index, name, expected_name?}",
            has_tracks,
            playlist_assignment::rename
        ),
        cmd!(
            "track.playlist_delete",
            "Delete Alternate Playlists",
            [],
            None,
            "{track, index | indices, expected_name?}",
            has_tracks,
            playlist_assignment::delete
        ),
        cmd!(
            "track.playlist_reorder",
            "Reorder Alternate Playlist",
            [],
            None,
            "{track, index, to, expected_name?}",
            has_tracks,
            playlist_assignment::reorder
        ),
        cmd!(noundo "track.playlist_lane_height", "Resize Alternate Playlist Lane", [], None, "{track, index, height: points | null}", has_tracks, playlist_assignment::resize),
        cmd!(
            query "track.playlist_cycle_range",
            "Audition Alternate Audio in Selection",
            [],
            None,
            "{track?, start?, end?, direction?: next|previous} — preview one track's selection without editing its main playlist",
            always,
            crate::edit::playlist_cycle::cycle
        ),
        cmd!(
            query "track.playlist_audition",
            "Audition Alternate Playlist",
            [],
            None,
            "{track, playlist: alternate index} — toggle playback of this take on the track",
            always,
            crate::edit::playlist_cycle::audition
        ),
        cmd!(
            "track.show_target_playlist",
            "Show Target Playlist",
            ["Track"],
            Some("Shift+Right"),
            "{tracks?} — makes the target playlist the main playlist",
            has_selection,
            show_target
        ),
        cmd!(
            "track.next_playlist",
            "Show Next Playlist",
            ["Track"],
            Some("Shift+Down"),
            "{tracks?} — advances each track from its own active playlist",
            has_selection,
            |e, p| step_playlist(e, p, "track.next_playlist", true)
        ),
        cmd!(
            "track.previous_playlist",
            "Show Previous Playlist",
            ["Track"],
            Some("Shift+Up"),
            "{tracks?} — steps back from each track's own active playlist",
            has_selection,
            |e, p| step_playlist(e, p, "track.previous_playlist", false)
        ),
        cmd!(
            "track.toggle_recent_playlist",
            "Toggle Recent Playlist",
            ["Track"],
            Some("Ctrl+Alt+Shift+Left"),
            "{tracks?} — swaps to the previously shown playlist",
            has_selection,
            toggle_recent
        ),
    ]
}

fn convert_aux(e: &mut Engine, p: &Value) -> Result<Value> {
    let tracks = tracks_required(e, "track.convert_aux_to_folder", p)?;
    let s = e.session_mut();
    let mut out = Vec::new();
    for t in &tracks {
        let Some(tr) = s.track(*t) else { continue };
        if tr.kind != TrackKind::Aux {
            continue;
        }
        let input = tr.mixer.input.clone();
        if let Some(tr) = s.track_mut(*t) {
            tr.kind = TrackKind::Folder;
            tr.folder_open = true;
        }
        let mut members = 0;
        if let Route::Bus(_) = input {
            for m in s.tracks.iter_mut().filter(|m| m.id != *t && m.mixer.output == input) {
                m.folder = Some(*t);
                members += 1;
            }
        }
        out.push(json!({"track": t, "members": members}));
    }
    if out.is_empty() {
        return Err(bad("track.convert_aux_to_folder", "select one or more aux input tracks"));
    }
    Ok(json!({"converted": out}))
}

fn extract_midi(e: &mut Engine, p: &Value) -> Result<Value> {
    let tracks = tracks_required(e, "track.extract_midi", p)?;
    let s = e.session_mut();
    let mut out = Vec::new();
    for t in &tracks {
        let Some(src) = s.track(*t).cloned() else { continue };
        if !src.kind.is_midi() {
            continue;
        }
        let midi: Vec<Clip> = src.clips().iter().filter(|c| matches!(c.content, ClipContent::Midi { .. })).cloned().collect();
        let nt = s.add_track(TrackKind::Midi, ChannelFormat::Mono, Some(&format!("{} MIDI", src.name)));
        if let (Some(i), Some(ni)) = (s.track_index(*t), s.track_index(nt)) {
            let tr = s.tracks.remove(ni);
            s.tracks.insert((i + 1).min(s.tracks.len()), tr);
        }
        let mut clips = Vec::new();
        for mut c in midi {
            c.id = s.new_clip_id();
            clips.push(c);
        }
        let n = clips.len();
        if let Some(pl) = s.track_mut(nt).and_then(Track::playlist_mut) {
            pl.clips = clips;
            pl.sort();
        }
        if let Some(tr) = s.track_mut(nt) {
            tr.color = src.color;
            tr.ticks_timebase = src.ticks_timebase;
        }
        out.push(json!({"from": t, "track": nt, "clips": n}));
    }
    if out.is_empty() {
        return Err(bad("track.extract_midi", "select a MIDI or instrument track"));
    }
    Ok(json!({"tracks": out}))
}

fn preset_tags(p: &Value) -> Result<Vec<&str>> {
    let Some(tags) = p.get("tags") else { return Ok(Vec::new()) };
    let tags = tags.as_array().ok_or_else(|| bad("track.save_preset", "`tags` must list text tags"))?;
    let mut unique = std::collections::HashSet::new();
    let mut result = Vec::new();
    for tag in tags {
        let tag = tag.as_str().ok_or_else(|| bad("track.save_preset", "each tag must be text"))?.trim();
        if !tag.is_empty() && unique.insert(tag.to_lowercase()) {
            result.push(tag);
        }
    }
    Ok(result)
}

fn save_preset(e: &mut Engine, p: &Value) -> Result<Value> {
    let choices = recall::choices(p, "track.save_preset")?;
    let tags = preset_tags(p)?;
    let path = str_param(p, "path").filter(|x| !x.trim().is_empty()).ok_or_else(|| bad("track.save_preset", "`path` required"))?.to_string();
    let t = tracks_required(e, "track.save_preset", p)?;
    let first = *t.first().ok_or_else(|| bad("track.save_preset", "no track"))?;
    let tr = e.session().track(first).ok_or_else(|| bad("track.save_preset", "no track"))?;
    let include_members = p
        .get("include_members")
        .map(|value| value.as_bool().ok_or_else(|| bad("track.save_preset", "`include_members` must be a boolean")))
        .transpose()?;
    let mut preset = match include_members {
        Some(include) if tr.is_folder() => folder_preset::capture_with_choices(e.session(), tr, include, choices)?,
        Some(true) => return Err(bad("track.save_preset", "select a folder to include its members")),
        _ => json!({
            "format": PRESET_FORMAT,
            "version": 1,
            "name": tr.name,
            "kind": tr.kind.id(),
            "width": tr.format.label(),
            "color": tr.color,
            "mixer": tr.mixer,
            "send_routing": preset_sends::SavedSendRouting::capture(e.session(), tr),
            "instrument": tr.instrument,
            "elastic": tr.elastic,
            "comments": tr.comments,
        }),
    };
    if let Some(choices) = choices {
        preset["recall"] = json!(choices);
        if preset["version"] == 1 {
            preset["automation"] = json!(tr.automation);
        }
    }
    if let Some(media) = p.get("media").filter(|media| media.is_object()) {
        let range = range_param(e, "track.save_preset", media)?;
        if let Some(media) = save_preset_media(e.session(), first, range, &path)? {
            preset["media"] = media;
            preset["automation"] = json!(tr.automation);
        }
    }
    if !tags.is_empty() {
        preset["tags"] = json!(tags);
    }
    let text = serde_json::to_string_pretty(&preset).map_err(|err| EngineError::Io(err.to_string()))?;
    crate::io::write_file(&path, text.as_bytes())?;
    Ok(json!({"path": path, "track": first}))
}

/// Copy the clips inside `range` and the audio they read into a folder beside the preset, so the
/// preset still opens after its original project and media are moved.
fn save_preset_media(s: &Session, track: TrackId, range: soundcraft_time::Range, preset_path: &str) -> Result<Option<Value>> {
    let Some(track) = s.track(track) else { return Ok(None) };
    let clips: Vec<Clip> = track.clips().iter().filter(|clip| clip.start < range.end && clip.range().end > range.start).cloned().collect();
    if clips.is_empty() {
        return Ok(None);
    }
    let origin = clips.iter().map(|clip| clip.start).min().unwrap_or(range.start);
    let media_dir = preset_media_dir(preset_path);
    crate::io::make_dir(&media_dir)?;
    let mut sources = Vec::new();
    let mut saved = Vec::new();
    for clip in clips {
        let source_index = match &clip.content {
            ClipContent::Audio { source, .. } => {
                if let Some(index) = sources.iter().position(|entry: &Value| entry["id"].as_u64() == Some(source.0)) {
                    Some(index)
                } else {
                    let Some(audio) = s.pool.get(*source) else {
                        return Err(EngineError::Io(format!("{preset_path}: audio for `{}` is unavailable", clip.name)));
                    };
                    let name = format!("media_{}.wav", sources.len());
                    let bytes = craft_audio::encode(&audio.buffer, &craft_audio::EncodeOptions::default())
                        .map_err(|error| EngineError::Io(format!("{preset_path}: {error}")))?;
                    let path = media_dir.join(&name);
                    crate::io::write_file(path.to_string_lossy().as_ref(), &bytes)?;
                    let index = sources.len();
                    sources.push(json!({"id": source.0, "path": name, "channels": audio.buffer.num_channels()}));
                    Some(index)
                }
            }
            _ => None,
        };
        let mut clip = clip;
        clip.start = clip.start.saturating_sub(origin);
        clip.id = soundcraft_model::ClipId(0);
        saved.push(json!({"clip": clip, "source": source_index}));
    }
    Ok(Some(json!({"origin": origin, "clips": saved, "sources": sources})))
}

/// Load persistent mixer settings while retaining destination routing and live input flags.
fn load_preset(e: &mut Engine, p: &Value) -> Result<Value> {
    let path = str_param(p, "path").ok_or_else(|| bad("track.load_preset", "`path` required"))?;
    let at = cmd::position_param(e, "track.load_preset", p, "at")?.unwrap_or(0);
    let tracks = recall_preset(e, "track.load_preset", p, path, None, at, true)?;
    Ok(json!({"tracks": tracks}))
}

const RECALL_INSERTS: &str = "track.recall_preset_inserts";
const RECALL_SENDS: &str = "track.recall_preset_sends";

fn recall_preset_component(e: &mut Engine, p: &Value, command: &str, recall: PresetRecall) -> Result<Value> {
    let track = track_param(e, command, p, "track")?.ok_or_else(|| bad(command, "`track` required"))?;
    let path = str_param(p, "path").ok_or_else(|| bad(command, "`path` required"))?;
    let options = json!({"track": track, "recall": recall});
    let tracks = recall_preset(e, command, &options, path, None, 0, false)?;
    Ok(json!({"tracks": tracks}))
}

fn import_presets(e: &mut Engine, p: &Value) -> Result<Value> {
    const CMD: &str = "track.import_presets";
    let raw =
        p.get("paths").and_then(Value::as_array).filter(|paths| !paths.is_empty()).ok_or_else(|| bad(CMD, "`paths` must list one or more files"))?;
    let paths = raw
        .iter()
        .map(|path| path.as_str().filter(|path| !path.trim().is_empty()).ok_or_else(|| bad(CMD, "each preset path must be a file name")))
        .collect::<Result<Vec<_>>>()?;
    let at = cmd::position_param(e, CMD, p, "at")?.unwrap_or(0);
    let s = e.session();
    let position = s.tracks.iter().position(|track| track.kind == TrackKind::Master).unwrap_or(s.tracks.len());
    let mut imported = Vec::new();
    for path in paths {
        let tracks = recall_preset(e, CMD, p, path, Some(position + imported.len()), at, true)?;
        imported.extend(tracks);
    }
    e.session_mut().edit.selected_tracks = imported.clone();
    Ok(json!({"tracks": imported}))
}

fn recall_preset(e: &mut Engine, id: &str, p: &Value, path: &str, position: Option<usize>, at: Samples, load_media: bool) -> Result<Vec<TrackId>> {
    let text = crate::io::read_text(path)?;
    let v: Value = serde_json::from_str(&text).map_err(|err| EngineError::Io(format!("{path}: {err}")))?;
    if v.get("format").and_then(Value::as_str) != Some(PRESET_FORMAT) {
        return Err(EngineError::Io(format!("{path}: not a SoundCraft track preset")));
    }
    let saved = recall::choices(&v, id)?;
    let choices = recall::choices(p, id)?.or(saved);
    match v.get("version").and_then(Value::as_u64) {
        Some(folder_preset::VERSION) if id == RECALL_INSERTS => return Err(bad(id, "Choose a single-track preset to recall its inserts")),
        Some(folder_preset::VERSION) if id == RECALL_SENDS => return Err(bad(id, "Choose a single-track preset to recall its sends")),
        Some(folder_preset::VERSION) => return folder_preset::restore_with_choices(e, v, choices.unwrap_or(PresetRecall::FOLDER), position),
        None | Some(1) => {}
        Some(version) => return Err(EngineError::Io(format!("{path}: unsupported track preset version {version}"))),
    }
    let choices = choices.unwrap_or(PresetRecall::LEGACY);
    let tracks = if let Some(position) = position { vec![new_preset_track(e, id, &v, position)?] } else { tracks_required(e, id, p)? };
    if choices == PresetRecall::default() {
        return Ok(tracks);
    }
    let mut mixer: soundcraft_model::Mixer =
        serde_json::from_value(v.get("mixer").cloned().unwrap_or(Value::Null)).map_err(|err| EngineError::Io(format!("{path}: {err}")))?;
    mixer.sanitize();
    let send_routing: Option<preset_sends::SavedSendRouting> = if id == RECALL_SENDS {
        let saved = v
            .get("send_routing")
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .map_err(|error| bad(id, format!("Invalid send routing in the preset ({error})")))?;
        preset_sends::map_destinations(e.session(), &mut mixer, saved.as_ref()).map_err(|error| bad(id, error))?;
        saved
    } else {
        None
    };
    if position.is_some() {
        // Importing a new track leaves its saved bus sends unassigned. Explicit send recall
        // validates and resolves the destination paths against the open session.
        for send in mixer.sends.iter_mut().flatten() {
            if matches!(send.target, Route::Bus(_)) {
                send.target = Route::None;
            }
        }
    }
    let instrument: Option<Insert> = v.get("instrument").cloned().and_then(|x| serde_json::from_value(x).ok());
    let mut automation: Option<Vec<AutomationLane>> = if choices.automation {
        v.get("automation").cloned().map(serde_json::from_value).transpose().map_err(|err| EngineError::Io(format!("{path}: {err}")))?
    } else {
        None
    };
    recall::sanitize_automation(automation.as_deref_mut());
    let comments = v.get("comments").and_then(Value::as_str);
    let s = e.session_mut();
    for t in &tracks {
        if let Some(tr) = s.track_mut(*t) {
            choices.apply(tr, &mixer, automation.as_deref(), comments);
            if choices.instrument && tr.kind == TrackKind::Instrument && instrument.is_some() {
                tr.instrument = instrument.clone();
            }
        }
    }
    if let Some(routes) = send_routing {
        for &track in &tracks {
            routes.apply_activity(s, track);
        }
    }
    if load_media
        && let Some(media) = v.get("media")
        && let Some(&track) = tracks.first()
    {
        if let Some(mut lanes) = v.get("automation").cloned().and_then(|lanes| serde_json::from_value::<Vec<AutomationLane>>(lanes).ok()) {
            let origin = media.get("origin").and_then(Value::as_i64).unwrap_or(0);
            for lane in &mut lanes {
                for point in &mut lane.points {
                    point.at = point.at.saturating_add(at).saturating_sub(origin);
                }
            }
            if let Some(track) = s.track_mut(track) {
                track.automation = lanes;
            }
        }
        recall_preset_media(s, track, media, path, at)?;
    }
    Ok(tracks)
}

fn preset_media_dir(preset_path: &str) -> std::path::PathBuf {
    Path::new(preset_path).with_extension(format!(
        "{}media",
        Path::new(preset_path).extension().and_then(std::ffi::OsStr::to_str).map_or(String::new(), |extension| format!("{extension}."))
    ))
}

fn recall_preset_media(s: &mut Session, track: TrackId, media: &Value, preset_path: &str, at: Samples) -> Result<()> {
    let dir = preset_media_dir(preset_path);
    let mut sources = std::collections::BTreeMap::new();
    for source in media.get("sources").and_then(Value::as_array).into_iter().flatten() {
        let Some(id) = source.get("id").and_then(Value::as_u64) else { continue };
        let Some(name) = source.get("path").and_then(Value::as_str) else { continue };
        let path = dir.join(name);
        let bytes = crate::io::read_file(&path)?;
        let (_, audio) = craft_audio::decode(&bytes, None).map_err(|error| EngineError::Io(format!("{}: {error}", path.display())))?;
        let new_id = crate::io::add_source(
            s,
            &format!("Preset {}", Path::new(name).file_stem().and_then(std::ffi::OsStr::to_str).unwrap_or("audio")),
            audio,
            Some(path.to_string_lossy().as_ref()),
            FileFormat::Wav,
        );
        sources.insert(id, new_id);
    }
    let mut clips = Vec::new();
    for entry in media.get("clips").and_then(Value::as_array).into_iter().flatten() {
        let Some(mut clip) = entry.get("clip").cloned().and_then(|clip| serde_json::from_value::<Clip>(clip).ok()) else { continue };
        if let ClipContent::Audio { source, .. } = &mut clip.content {
            let Some(mapped) = sources.get(&source.0).copied() else { continue };
            *source = mapped;
        }
        clip.id = s.new_clip_id();
        clip.start = at.saturating_add(clip.start);
        clips.push(clip);
    }
    if let Some(track) = s.track_mut(track)
        && let Some(playlist) = track.playlist_mut()
    {
        playlist.clips.extend(clips);
    }
    Ok(())
}

fn new_preset_track(e: &mut Engine, id: &str, preset: &Value, position: usize) -> Result<TrackId> {
    let kind = str_param(preset, "kind").and_then(TrackKind::from_id).ok_or_else(|| bad(id, "the preset has no valid track kind"))?;
    let format = str_param(preset, "width").and_then(ChannelFormat::from_id).ok_or_else(|| bad(id, "the preset has no valid track width"))?;
    let s = e.session_mut();
    let name = s.unique_track_name(str_param(preset, "name").unwrap_or(kind.default_name()));
    let color = preset.get("color").cloned().and_then(|color| serde_json::from_value(color).ok()).unwrap_or_else(|| s.next_track_color());
    let id = TrackId(s.alloc());
    let mut track = Track::new(id, name, kind, format, color);
    if kind == TrackKind::Master {
        track.mixer.input = Route::Main;
    }
    track.elastic = str_param(preset, "elastic").map(str::to_owned);
    s.tracks.insert(position, track);
    Ok(crate::no_input::assign_first_input(s, id))
}

fn bypass_where(e: &mut Engine, p: &Value, pick: fn(usize, Option<Category>) -> bool) -> Result<Value> {
    let tracks = tracks_required(e, "track.bypass_inserts", p)?;
    let s = e.session_mut();
    let hits = |tr: &Track| -> Vec<usize> {
        tr.mixer
            .inserts
            .iter()
            .enumerate()
            .filter_map(|(i, x)| x.as_ref().map(|ins| (i, ins)))
            .filter(|(i, ins)| pick(*i, soundcraft_dsp::plugin_info(&ins.plugin).map(|info| info.category)))
            .map(|(i, _)| i)
            .collect()
    };
    let all_bypassed = tracks
        .iter()
        .filter_map(|t| s.track(*t))
        .all(|tr| hits(tr).iter().all(|i| tr.mixer.inserts.get(*i).and_then(Option::as_ref).is_some_and(|x| x.bypass)));
    let target = p.get("bypass").and_then(Value::as_bool).unwrap_or(!all_bypassed);
    let mut n = 0;
    for t in &tracks {
        let Some(tr) = s.track_mut(*t) else { continue };
        for i in hits(tr) {
            if let Some(Some(ins)) = tr.mixer.inserts.get_mut(i) {
                ins.bypass = target;
                n += 1;
            }
        }
    }
    Ok(json!({"bypass": target, "inserts": n}))
}

pub(super) fn mute_sends_where(e: &mut Engine, p: &Value, from: usize, to: usize) -> Result<Value> {
    let tracks = tracks_required(e, "track.mute_sends", p)?;
    let s = e.session_mut();
    let all_muted = tracks.iter().filter_map(|t| s.track(*t)).all(|tr| tr.mixer.sends.iter().skip(from).take(to - from).flatten().all(|x| x.mute));
    let target = p.get("mute").and_then(Value::as_bool).unwrap_or(!all_muted);
    let mut n = 0;
    for t in &tracks {
        if let Some(tr) = s.track_mut(*t) {
            for snd in tr.mixer.sends.iter_mut().skip(from).take(to - from).flatten() {
                snd.mute = target;
                n += 1;
            }
        }
    }
    Ok(json!({"mute": target, "sends": n}))
}

/// Real-time properties for a track (stored by Event › MIDI Real-Time Properties).
pub struct Rtp {
    pub velocity: i64,
    pub transpose: i64,
    pub duration_pct: f64,
    pub delay_ticks: i64,
    pub delay_samples: Samples,
    pub quantize: soundcraft_mix::MidiRtpQuantize,
}

pub fn rtp_of(s: &Session, t: TrackId) -> Rtp {
    let v = |name: &str, d: f64| s.edit.value(&track_key("rtp", t, name), d);
    let delay_ms = soundcraft_mix::midi_rtp_delay_ms(s, t);
    Rtp {
        velocity: v("velocity", 0.0).clamp(-127.0, 127.0) as i64,
        transpose: v("transpose", 0.0).clamp(-127.0, 127.0) as i64,
        duration_pct: v("duration", 100.0).clamp(1.0, 1000.0),
        delay_ticks: if delay_ms.is_some() { 0 } else { v("delay", 0.0).clamp(-1e7, 1e7) as i64 },
        delay_samples: delay_ms.map_or(0, |ms| s.sample_rate.samples(ms / 1000.0)),
        quantize: soundcraft_mix::midi_rtp_quantize(s, t),
    }
}

/// Represent the shifted playback span and its event positions in the clip's new local ticks.
fn bake_fixed_midi_delay(clip: &mut Clip, tempo: &TempoMap, rate: SampleRate, delay: Samples) {
    let ClipContent::Midi { sequence } = &mut clip.content else { return };
    let old_base = tempo.samples_to_ticks(clip.start, rate);
    clip.start = clip.start.saturating_add(delay);
    let new_base = tempo.samples_to_ticks(clip.start, rate);
    let rebase = |tick: i64| {
        let at = tempo.tick_to_samples(old_base.saturating_add(tick), rate).saturating_add(delay);
        tempo.samples_to_ticks(at, rate).saturating_sub(new_base)
    };
    for note in &mut sequence.notes {
        let end = rebase(note.end());
        note.start = rebase(note.start);
        note.length = end.saturating_sub(note.start).max(1);
    }
    for event in &mut sequence.ctrls {
        event.tick = rebase(event.tick);
    }
    for event in &mut sequence.sysex {
        event.tick = rebase(event.tick);
    }
    sequence.sort();
}

fn write_rtp(e: &mut Engine, p: &Value) -> Result<Value> {
    let command = "track.write_midi_rtp";
    let tracks = tracks_required(e, command, p)?;
    let snapshot = e.session();
    if tracks.iter().any(|track| {
        rtp_of(snapshot, *track).delay_samples != 0
            && snapshot
                .track(*track)
                .is_some_and(|track| track.clips().iter().any(|clip| matches!(clip.content, ClipContent::Midi { .. }) && crate::edit::locked(clip)))
    }) {
        return Err(bad(command, "unlock the MIDI clips before writing a fixed-time delay"));
    }
    let s = e.session_mut();
    let mut notes = 0;
    let tempo = s.tempo.clone();
    let rate = s.sample_rate;
    for t in &tracks {
        let r = rtp_of(s, *t);
        let Some(pl) = s.track_mut(*t).and_then(Track::playlist_mut) else { continue };
        for c in &mut pl.clips {
            let base = tempo.samples_to_ticks(c.start, rate);
            let end = tempo.samples_to_ticks(c.end(), rate).saturating_sub(base);
            let ClipContent::Midi { sequence } = &mut c.content else { continue };
            for n in &mut sequence.notes {
                n.velocity = (i64::from(n.velocity) + r.velocity).clamp(1, 127) as u8;
                n.pitch = (i64::from(n.pitch) + r.transpose).clamp(0, 127) as u8;
                n.length = ((n.length as f64 * r.duration_pct / 100.0).round() as i64).max(1);
                n.start = r.quantize.start(n.start, base, end).saturating_add(r.delay_ticks).max(0);
                notes += 1;
            }
            // Playback delays controller events too, but ignores those before tick 0 (hidden by a start trim).
            for c in sequence.ctrls.iter_mut().filter(|c| c.tick >= 0) {
                c.tick = c.tick.saturating_add(r.delay_ticks).max(0);
            }
            if r.delay_samples != 0 {
                bake_fixed_midi_delay(c, &tempo, rate, r.delay_samples);
            } else {
                sequence.sort();
            }
        }
        if r.delay_samples != 0 {
            pl.sort();
        }
        let pre = format!("rtp.{}.", t.0);
        s.edit.values.retain(|k, _| !k.starts_with(&pre));
    }
    Ok(json!({"notes": notes}))
}

fn trim_write(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "track.trim_automation_write";
    let tracks = tracks_required(e, id, p)?;
    let r = range_param(e, id, p)?;
    if r.is_empty() {
        return Err(bad(id, "the selection is empty"));
    }
    let db = p.get("db").and_then(Value::as_f64).filter(|v| v.is_finite()).ok_or_else(|| bad(id, "`db` required"))?.clamp(-144.0, 24.0) as f32;
    let s = e.session_mut();
    for t in &tracks {
        if let Some(tr) = s.track_mut(*t) {
            tr.lane_mut(&trim_param()).write_range(r.start, r.end, db, 0.0);
        }
    }
    Ok(json!({"db": db}))
}

fn summed_level_points(
    level: Option<&AutomationLane>,
    fader: f32,
    offset: &AutomationLane,
    offset_default: f32,
) -> Vec<soundcraft_model::AutomationPoint> {
    let mut times: Vec<_> = offset.points.iter().map(|point| point.at).collect();
    if let Some(lane) = level {
        times.extend(lane.points.iter().map(|point| point.at));
    }
    times.sort_unstable();
    times.dedup();
    times
        .into_iter()
        .map(|at| {
            let base = level.map_or(fader, |lane| lane.value_at(at, fader));
            let value = (base + offset.value_at(at, offset_default)).clamp(f32::MIN, f32::MAX);
            soundcraft_model::AutomationPoint { at, value }
        })
        .collect()
}

/// Add a VCA offset to its member's volume automation using the ordinary fader range.
fn add_to_volume(tr: &mut Track, offset: &AutomationLane, offset_default: f32) {
    let points = summed_level_points(tr.lane(&AutoParam::Volume), tr.mixer.volume_db, offset, offset_default);
    if points.is_empty() {
        tr.mixer.volume_db = (tr.mixer.volume_db + offset_default).clamp(-144.0, 12.0);
        return;
    }
    let lane = tr.lane_mut(&AutoParam::Volume);
    lane.points.clear();
    for point in points {
        lane.set_point(point.at, point.value);
    }
}

fn merge_trim_lane(track: &mut Track, level: &AutoParam, fader: f32, param: &AutoParam) -> bool {
    let Some(trim) = track.lane(param) else { return false };
    let merged = !trim.points.is_empty();
    if merged {
        // The mixer applies its gain limits after summing, including ramps that cross a limit.
        let points = summed_level_points(track.lane(level), fader, trim, 0.0);
        track.lane_mut(level).points = points;
    }
    track.automation.retain(|lane| lane.param != *param);
    merged
}

pub(super) fn merge_fader_trim(track: &mut Track) -> bool {
    let volume = track.mixer.volume_db;
    let mut merged = merge_trim_lane(track, &AutoParam::Volume, volume, &trim_param());
    for slot in 0..soundcraft_model::SEND_SLOTS {
        if let Some(send) = track.mixer.sends.get(slot).and_then(Option::as_ref) {
            let fader = send.level_db;
            merged |= merge_trim_lane(track, &AutoParam::SendLevel(slot as u8), fader, &soundcraft_model::send_trim_param(slot));
        }
    }
    merged
}

fn coalesce_trim(e: &mut Engine, p: &Value) -> Result<Value> {
    let tracks = tracks_required(e, "track.coalesce_trim", p)?;
    let s = e.session_mut();
    let mut n = 0;
    for t in tracks {
        if let Some(track) = s.track_mut(t) {
            n += usize::from(merge_fader_trim(track));
        }
    }
    Ok(json!({"tracks": n}))
}

pub(super) fn clear_trim(e: &mut Engine, p: &Value) -> Result<Value> {
    let tracks = tracks_required(e, "track.clear_trim_automation", p)?;
    let s = e.session_mut();
    let mut n = 0;
    for t in &tracks {
        let Some(tr) = s.track_mut(*t) else { continue };
        let before = tr.automation.len();
        tr.automation.retain(|lane| lane.param != trim_param() && soundcraft_model::send_trim_slot(&lane.param).is_none());
        if tr.automation.len() < before {
            n += 1;
        }
    }
    Ok(json!({"tracks": n}))
}

fn coalesce_vca(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "track.coalesce_vca";
    let picked = tracks_param(e, id, p)?;
    let s = e.session_mut();
    let vcas: Vec<TrackId> = if picked.is_empty() {
        s.tracks.iter().filter(|t| t.kind == TrackKind::Vca).map(|t| t.id).collect()
    } else {
        picked.into_iter().filter(|t| s.track(*t).is_some_and(|x| x.kind == TrackKind::Vca)).collect()
    };
    if vcas.is_empty() {
        return Err(bad(id, "select a VCA master"));
    }
    let mut out = Vec::new();
    for v in vcas {
        let Some(vca) = s.track(v).cloned() else { continue };
        let lane = vca.lane(&AutoParam::Volume).cloned().unwrap_or_else(|| AutomationLane::new(AutoParam::Volume));
        let level = vca.mixer.volume_db;
        let members: Vec<TrackId> = s.tracks.iter().filter(|t| t.mixer.vca == Some(v.0)).map(|t| t.id).collect();
        for m in &members {
            if let Some(tr) = s.track_mut(*m) {
                add_to_volume(tr, &lane, level);
            }
        }
        if let Some(tr) = s.track_mut(v) {
            tr.automation.retain(|l| l.param != AutoParam::Volume);
            tr.mixer.volume_db = 0.0;
        }
        out.push(json!({"vca": v, "members": members}));
    }
    Ok(json!({"coalesced": out}))
}

fn designate_target(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "track.designate_target_playlist";
    let tracks = tracks_required(e, id, p)?;
    let index = match p.get("index") {
        None | Some(Value::Null) => None,
        Some(value) => {
            let index = value.as_u64().ok_or_else(|| bad(id, "`index` must be a nonnegative integer"))?;
            Some(usize::try_from(index).map_err(|_| bad(id, "no such playlist"))?)
        }
    };
    let s = e.session_mut();
    let mut out = Vec::new();
    for t in &tracks {
        let Some(tr) = s.track(*t) else { continue };
        let i = index.unwrap_or(tr.active_playlist);
        if i >= tr.playlists.len() {
            return Err(bad(id, "no such playlist"));
        }
        s.edit.values.insert(format!("playlist.target.{}", t.0), i as f64);
        out.push(json!({"track": t, "target": i}));
    }
    Ok(json!({"tracks": out}))
}

fn show_target(e: &mut Engine, p: &Value) -> Result<Value> {
    let tracks = tracks_required(e, "track.show_target_playlist", p)?;
    let s = e.session_mut();
    let mut n = 0;
    for t in &tracks {
        if let Some(i) = target_playlist(s, *t)
            && activate_playlist(s, *t, i)
        {
            n += 1;
        }
    }
    Ok(json!({"shown": n}))
}

fn step_playlist(e: &mut Engine, p: &Value, id: &str, forward: bool) -> Result<Value> {
    let tracks = tracks_required(e, id, p)?;
    let s = e.session_mut();
    let mut shown = 0;
    for track in tracks {
        let Some(tr) = s.track(track).filter(|tr| tr.playlists.len() > 1 && tr.active_playlist < tr.playlists.len()) else { continue };
        let index =
            if forward { (tr.active_playlist + 1) % tr.playlists.len() } else { tr.active_playlist.checked_sub(1).unwrap_or(tr.playlists.len() - 1) };
        shown += usize::from(activate_playlist(s, track, index));
    }
    Ok(json!({"shown": shown}))
}

fn toggle_recent(e: &mut Engine, p: &Value) -> Result<Value> {
    let tracks = tracks_required(e, "track.toggle_recent_playlist", p)?;
    let s = e.session_mut();
    let mut n = 0;
    for t in &tracks {
        let recent = s.edit.values.get(&format!("playlist.recent.{}", t.0)).copied().filter(|v| v.is_finite() && *v >= 0.0);
        if let Some(i) = recent
            && activate_playlist(s, *t, i as usize)
        {
            n += 1;
        }
    }
    Ok(json!({"toggled": n}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bypass_by_category_and_range() {
        let mut e = crate::demo::demo_engine();
        let kick = e.session().track_by_name("Kick").unwrap().id;
        e.execute("edit.select", &json!({"tracks": [kick.0]})).unwrap();
        e.execute("track.bypass_dynamics", &json!({})).unwrap();
        let tr = e.session().track(kick).unwrap();
        assert!(tr.mixer.inserts[1].as_ref().unwrap().bypass, "compressor bypassed");
        assert!(!tr.mixer.inserts[0].as_ref().unwrap().bypass, "EQ untouched");
        e.execute("track.bypass_eq", &json!({})).unwrap();
        assert!(e.session().track(kick).unwrap().mixer.inserts[0].as_ref().unwrap().bypass);
        e.execute("track.bypass_inserts_ae", &json!({})).unwrap();
        let tr = e.session().track(kick).unwrap();
        assert!(tr.mixer.inserts.iter().flatten().all(|i| !i.bypass), "A-E toggles back off when all are bypassed");
    }

    #[test]
    fn mute_sends_subset() {
        let mut e = crate::demo::demo_engine();
        e.execute("edit.select", &json!({"tracks": ["Snare"]})).unwrap();
        e.execute("track.mute_sends_fj", &json!({})).unwrap();
        assert!(!e.session().track_by_name("Snare").unwrap().mixer.sends[0].as_ref().unwrap().mute);
        e.execute("track.mute_sends_ae", &json!({})).unwrap();
        assert!(e.session().track_by_name("Snare").unwrap().mixer.sends[0].as_ref().unwrap().mute);
        e.execute("track.mute_sends", &json!({})).unwrap();
        assert!(!e.session().track_by_name("Snare").unwrap().mixer.sends[0].as_ref().unwrap().mute);
    }

    #[test]
    fn extract_midi_copies_clips() {
        let mut e = crate::demo::demo_engine();
        e.execute("edit.select", &json!({"tracks": ["Keys"]})).unwrap();
        let r = e.execute("track.extract_midi", &json!({})).unwrap();
        let nt = TrackId(r["tracks"][0]["track"].as_u64().unwrap());
        let tr = e.session().track(nt).unwrap();
        assert_eq!(tr.kind, TrackKind::Midi);
        assert_eq!(tr.clips().len(), e.session().track_by_name("Keys").unwrap().clips().len());
        assert_ne!(tr.clips()[0].id, e.session().track_by_name("Keys").unwrap().clips()[0].id);
    }

    #[test]
    fn convert_aux_adopts_members() {
        let mut e = crate::demo::demo_engine();
        let s = e.session_mut();
        let verb = s.track_by_name("Verb").unwrap().id;
        let bus = match s.track(verb).unwrap().mixer.input.clone() {
            Route::Bus(b) => b,
            _ => panic!("demo verb is fed by a bus"),
        };
        let pad = s.track_by_name("Pad").unwrap().id;
        s.track_mut(pad).unwrap().mixer.output = Route::Bus(bus);
        e.execute("edit.select", &json!({"tracks": [verb.0]})).unwrap();
        e.execute("track.convert_aux_to_folder", &json!({})).unwrap();
        assert_eq!(e.session().track(verb).unwrap().kind, TrackKind::Folder);
        assert_eq!(e.session().track(pad).unwrap().folder, Some(verb));
    }

    /// A preset transfers persistent mix settings without replacing live destination states.
    #[test]
    fn preset_round_trip() {
        let dir = std::env::temp_dir().join(format!("sc-preset-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("bass.json").to_string_lossy().into_owned();
        let mut e = crate::demo::demo_engine();
        e.execute("edit.select", &json!({"tracks": ["Bass"]})).unwrap();
        e.execute("track.save_preset", &json!({"path": path})).unwrap();
        e.execute("edit.select", &json!({"tracks": ["Hats"]})).unwrap();
        let hats = e.session().track_by_name("Hats").unwrap().id;
        let original = e.session_mut().track_mut(hats).unwrap();
        original.comments = "Keep these notes".into();
        original.lane_mut(&AutoParam::Volume).set_point(100, -12.0);
        e.execute("mix.record_arm", &json!({"value": true})).unwrap();
        e.execute("mix.input_monitor", &json!({"value": true})).unwrap();
        e.execute("track.load_preset", &json!({"path": path})).unwrap();
        let hats = e.session().track_by_name("Hats").unwrap();
        assert_eq!(hats.mixer.inserts[0].as_ref().map(|i| i.plugin.as_str()), Some("compressor"));
        assert_eq!(hats.mixer.volume_db, -5.0);
        assert!(hats.mixer.record_arm && hats.mixer.input_monitor, "loading a preset keeps live input state");
        assert_eq!(hats.comments, "Keep these notes");
        assert_eq!(hats.lane(&AutoParam::Volume).unwrap().points[0].value, -12.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saved_recall_choices_apply_automation_and_comments_only() {
        let dir = std::env::temp_dir().join(format!("sc-preset-recall-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("recall.json");
        let mut e = crate::demo::demo_engine();
        let source = e.session().track_by_name("Bass").unwrap().id;
        let destination = e.session().track_by_name("Hats").unwrap().id;
        let from = e.session_mut().track_mut(source).unwrap();
        from.comments = "Recall these notes".into();
        from.lane_mut(&AutoParam::Volume).set_point(64, -7.0);
        from.lane_mut(&AutoParam::Volume).set_point(128, -1.0);
        let lanes = from.automation.clone();
        let to = e.session_mut().track_mut(destination).unwrap();
        to.comments = "Replace these notes".into();
        to.mixer.volume_db = -16.0;
        to.mixer.inserts[0] = Some(Insert::new("eq_7band"));
        let before = to.clone();

        e.execute("track.save_preset", &json!({"track": source, "path": path, "recall": {"automation": true, "comments": true, "inserts": false}}))
            .unwrap();
        let undo = e.undo_history().len();
        e.execute("track.load_preset", &json!({"track": destination, "path": path})).unwrap();
        let to = e.session().track(destination).unwrap();
        assert_eq!(to.comments, "Recall these notes");
        assert_eq!(to.automation, lanes);
        assert_eq!(to.mixer, before.mixer);
        assert_eq!(to.playlists, before.playlists);
        assert_eq!(e.undo_history().len(), undo + 1);
        assert!(e.undo());
        assert_eq!(e.session().track(destination).unwrap(), &before);

        e.execute("track.load_preset", &json!({"track": destination, "path": path, "recall": {"inserts": true}})).unwrap();
        let s = e.session();
        let to = s.track(destination).unwrap();
        assert_eq!(to.comments, before.comments);
        assert_eq!(to.automation, before.automation);
        assert_eq!(to.mixer.inserts, s.track(source).unwrap().mixer.inserts);
        assert_eq!(to.playlists, before.playlists);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn recall_preset_inserts_replaces_only_the_chain_and_undo_restores_parameters() {
        let dir = crate::autosave::create_unique_folder(&std::env::temp_dir(), "recall-inserts").unwrap();
        let path = dir.join("preset.json");
        let mut e = Engine::default();
        let s = e.session_mut();
        let donor = s.add_track(TrackKind::Instrument, ChannelFormat::Stereo, Some("Donor"));
        let receiver = s.add_track(TrackKind::Instrument, ChannelFormat::Stereo, Some("Receiver"));
        let bus = s.add_bus("Print", ChannelFormat::Stereo);
        let clip = Clip::midi(s.new_clip_id(), "Take", 32, 64, soundcraft_midi::Sequence::default());
        let mut saved = Insert::new("compressor");
        saved.params.insert("threshold".into(), -20.0);
        let source = s.track_mut(donor).unwrap();
        source.mixer.inserts[1] = Some(saved);
        source.mixer.volume_db = -24.0;
        source.instrument = Some(Insert::new("subtractive_synth"));

        let destination = s.track_mut(receiver).unwrap();
        let mut old = Insert::new("eq_7band");
        old.params.insert("gain".into(), 3.0);
        destination.mixer.inserts[0] = Some(old);
        destination.mixer.volume_db = -5.0;
        destination.mixer.output = Route::Bus(bus);
        let mut send = soundcraft_model::SendSlot::new(Route::Bus(bus));
        send.level_db = -13.0;
        destination.mixer.sends[0] = Some(send);
        let mut synth = Insert::new("subtractive_synth");
        synth.params.insert("attack".into(), 0.2);
        destination.instrument = Some(synth);
        destination.playlist_mut().unwrap().clips.push(clip);
        let original = destination.clone();
        let inserts = s.track(donor).unwrap().mixer.inserts.clone();

        e.execute("edit.select", &json!({"track": donor})).unwrap();
        e.execute("track.save_preset", &json!({"path": path, "track": donor, "recall": {"mixer": true, "inserts": false}})).unwrap();
        let history = e.undo_history().len();
        let mut expected = original.clone();
        expected.mixer.inserts = inserts;
        e.execute("track.recall_preset_inserts", &json!({"path": path, "track": receiver})).unwrap();
        assert_eq!(e.session().track(receiver), Some(&expected));
        assert_eq!(e.session().edit.selected_tracks, [donor]);
        assert_eq!(e.undo_history().len(), history + 1);
        assert!(e.undo());
        assert_eq!(e.session().track(receiver), Some(&original));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn recall_preset_sends_maps_saved_paths_and_rejects_missing_destinations_atomically() {
        use soundcraft_model::{OutputPath, SendSlot, inactive_send_flag};
        let dir = crate::autosave::create_unique_folder(&std::env::temp_dir(), "recall-sends").unwrap();
        let path = dir.join("sends.json");
        let mut source = Engine::default();
        let s = source.session_mut();
        let donor = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Donor"));
        let recorded_bus = s.add_bus("Foldback", ChannelFormat::Mono);
        let mut a = SendSlot::new(Route::Bus(recorded_bus));
        a.level_db = -15.0;
        a.pan = -0.25;
        a.pre_fader = true;
        a.follow_main_pan = false;
        let mut b = SendSlot::new(Route::Hardware("Monitor pair".into()));
        b.level_db = -19.0;
        s.track_mut(donor).unwrap().mixer.sends[0] = Some(a.clone());
        s.track_mut(donor).unwrap().mixer.sends[1] = Some(b.clone());
        s.edit.set_flag(&inactive_send_flag(donor, 1), true);
        source.execute("track.save_preset", &json!({"path": path, "track": donor, "recall": {"mixer": true}})).unwrap();

        let mut e = Engine::default();
        let s = e.session_mut();
        let target = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Target"));
        let unrelated = s.add_bus("Unrelated", ChannelFormat::Mono);
        assert_eq!(unrelated, recorded_bus, "the target's numeric ID alone would route to the wrong bus");
        let track = s.track_mut(target).unwrap();
        track.mixer.inserts[0] = Some(Insert::new("eq_7band"));
        track.mixer.volume_db = -6.0;
        track.lane_mut(&AutoParam::Volume).set_point(100, -11.0);
        track.mixer.sends[0] = Some(SendSlot::new(Route::Bus(unrelated)));
        s.edit.set_flag(&inactive_send_flag(target, 0), true);
        let params = json!({"path": path, "track": target});
        let reject = |e: &mut Engine, reason: &str| {
            let before = e.session_arc();
            let undo = e.undo_history().len();
            let error = e.execute("track.recall_preset_sends", &params).unwrap_err().to_string();
            assert!(error.contains(reason), "{error}");
            assert!(std::sync::Arc::ptr_eq(&before, &e.session_arc()));
            assert_eq!(e.undo_history().len(), undo);
        };
        reject(&mut e, "Send A: Bus `Foldback`");
        let mapped = e.session_mut().add_bus("Foldback", ChannelFormat::Mono);
        assert_ne!(mapped, recorded_bus);
        reject(&mut e, "Send B: output path `Monitor pair`");

        let s = e.session_mut();
        s.outputs.push(OutputPath { name: "Monitor pair".into(), first_channel: 2, format: ChannelFormat::Stereo });
        let before = e.session_arc();
        let undo = e.undo_history().len();
        let mut expected = before.track(target).unwrap().clone();
        a.target = Route::Bus(mapped);
        expected.mixer.sends[0] = Some(a);
        expected.mixer.sends[1] = Some(b);
        e.execute("track.recall_preset_sends", &params).unwrap();
        assert_eq!(e.session().track(target), Some(&expected));
        assert!(!e.session().edit.flag(&inactive_send_flag(target, 0)));
        assert!(e.session().edit.flag(&inactive_send_flag(target, 1)));
        assert_eq!(e.undo_history().len(), undo + 1);
        assert!(e.undo());
        assert_eq!(e.session(), before.as_ref());

        let mut legacy: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        legacy.as_object_mut().unwrap().remove("send_routing");
        legacy["mixer"]["sends"][0]["target"] = json!(Route::Bus(soundcraft_model::BusId(9999)));
        std::fs::write(&path, legacy.to_string()).unwrap();
        reject(&mut e, "Send A: Bus ID 9999");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn import_presets_keeps_file_order_and_undoes_every_track_as_one_edit() {
        let dir = std::env::temp_dir().join(format!("sc-preset-batch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let paths = [dir.join("master.json"), dir.join("voice.json")];
        let mut source = Engine::default();
        for (name, kind, plugin, db, path) in
            [("Master Template", "master", "eq_7band", -2.0, &paths[0]), ("Voice Template", "audio", "compressor", -11.0, &paths[1])]
        {
            let created = source.execute("track.new", &json!({"name": name, "kind": kind})).unwrap();
            let id = serde_json::from_value(created["tracks"][0].clone()).unwrap();
            let track = source.session_mut().track_mut(id).unwrap();
            track.mixer.inserts[0] = Some(Insert::new(plugin));
            track.mixer.volume_db = db;
            source.execute("track.save_preset", &json!({"path": path, "track": id})).unwrap();
        }

        let mut destination = Engine::default();
        destination.execute("track.new", &json!({"name": "Existing Master", "kind": "master"})).unwrap();
        let before = destination.session_arc();
        let undo = destination.undo_history().len();
        let result = destination.execute("track.import_presets", &json!({"paths": paths})).unwrap();
        let s = destination.session();
        assert_eq!(s.tracks.iter().map(|track| track.name.as_str()).collect::<Vec<_>>(), ["Master Template", "Voice Template", "Existing Master"]);
        assert_eq!(result["tracks"], json!([s.tracks[0].id, s.tracks[1].id]));
        assert_ne!(s.tracks[0].id, s.tracks[1].id);
        assert_eq!(s.tracks[0].mixer.inserts[0].as_ref().unwrap().plugin, "eq_7band");
        assert_eq!(s.tracks[1].mixer.inserts[0].as_ref().unwrap().plugin, "compressor");
        assert_eq!([s.tracks[0].mixer.volume_db, s.tracks[1].mixer.volume_db], [-2.0, -11.0]);
        assert_eq!(destination.undo_history().len(), undo + 1);
        assert!(destination.undo());
        assert_eq!(destination.session().tracks, before.tracks);

        let invalid = dir.join("missing.json");
        assert!(destination.execute("track.import_presets", &json!({"paths": [&paths[0], &invalid]})).is_err());
        assert_eq!(destination.session().tracks, before.tracks);
        assert_eq!(destination.undo_history().len(), undo);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rtp_written_into_notes() {
        let mut e = crate::demo::demo_engine();
        let keys = e.session().track_by_name("Keys").unwrap().id;
        let first = |e: &Engine| match &e.session().track(keys).unwrap().clips()[0].content {
            ClipContent::Midi { sequence } => sequence.notes[0],
            _ => panic!(),
        };
        let before = first(&e);
        let s = e.session_mut();
        s.edit.values.insert(track_key("rtp", keys, "transpose"), 12.0);
        s.edit.values.insert(track_key("rtp", keys, "velocity"), -10.0);
        e.execute("edit.select", &json!({"tracks": [keys.0]})).unwrap();
        e.execute("track.write_midi_rtp", &json!({})).unwrap();
        let after = first(&e);
        assert_eq!(after.pitch, before.pitch + 12);
        assert_eq!(after.velocity, before.velocity - 10);
        assert!(!e.session().edit.values.keys().any(|k| k.starts_with(&format!("rtp.{}.", keys.0))));
    }

    #[test]
    fn baking_millisecond_delay_preserves_sample_positions_across_a_tempo_change() {
        use soundcraft_midi::{CtrlEvent, CtrlKind, Note, Sequence};
        let mut e = Engine::default();
        let s = e.session_mut();
        s.tempo.set_tempo(0, 125.0).unwrap();
        s.tempo.set_tempo(3840, 62.5).unwrap();
        let track = s.add_track(TrackKind::Instrument, ChannelFormat::Stereo, None);
        let clip = s.new_clip_id();
        let original = Sequence {
            notes: vec![
                Note { start: 960, pitch: 60, length: 120, velocity: 82, release_velocity: 24, muted: false, channel: 0 },
                Note { start: 4800, pitch: 62, length: 120, velocity: 84, release_velocity: 26, muted: false, channel: 0 },
            ],
            ctrls: vec![CtrlEvent { tick: 3900, channel: 0, kind: CtrlKind::Cc(64), value: 80 }],
            ..Sequence::default()
        };
        s.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(Clip::midi(clip, "Fixed time", 0, 180_000, original.clone()));
        e.execute("event.midi_rtp", &json!({"track": track.0, "delay": 48})).unwrap();
        e.execute("event.midi_rtp", &json!({"track": track.0, "delay_ms": 20})).unwrap();
        let rtp = rtp_of(e.session(), track);
        assert_eq!((rtp.delay_ticks, rtp.delay_samples), (0, 960));
        e.execute("track.write_midi_rtp", &json!({"tracks":[track.0]})).unwrap();
        let s = e.session();
        let clip = s.find_clip(clip).unwrap().1;
        let tick = |tick| s.tempo.tick_to_samples(tick, s.sample_rate);
        let base = s.tempo.samples_to_ticks(clip.start, s.sample_rate);
        let ClipContent::Midi { sequence } = &clip.content else { panic!("MIDI clip required") };
        for (note, before) in sequence.notes.iter().zip(original.notes) {
            assert_eq!(tick(base + note.start), tick(before.start) + 960);
            assert_eq!(tick(base + note.end()), tick(before.end()) + 960);
            assert_eq!((note.pitch, note.velocity, note.release_velocity), (before.pitch, before.velocity, before.release_velocity));
        }
        assert_eq!(tick(base + sequence.ctrls[0].tick), tick(original.ctrls[0].tick) + 960);
        assert_eq!(rtp_of(s, track).delay_samples, 0);
    }

    #[test]
    fn rtp_delay_shifts_controller_events() {
        use soundcraft_midi::{CtrlEvent, CtrlKind};
        let mut e = crate::demo::demo_engine();
        let keys = e.session().track_by_name("Keys").unwrap().id;
        let s = e.session_mut();
        if let Some(pl) = s.track_mut(keys).and_then(Track::playlist_mut)
            && let ClipContent::Midi { sequence } = &mut pl.clips[0].content
        {
            sequence.ctrls.clear();
            sequence.ctrls.push(CtrlEvent { tick: 100, channel: 0, kind: CtrlKind::Cc(7), value: 90 });
            sequence.ctrls.push(CtrlEvent { tick: 200, channel: 0, kind: CtrlKind::PitchBend, value: 10 });
            sequence.ctrls.push(CtrlEvent { tick: -30, channel: 0, kind: CtrlKind::Cc(1), value: 5 });
        }
        s.edit.values.insert(track_key("rtp", keys, "delay"), 50.0);
        e.execute("edit.select", &json!({"tracks": [keys.0]})).unwrap();
        e.execute("track.write_midi_rtp", &json!({})).unwrap();
        let ClipContent::Midi { sequence } = &e.session().track(keys).unwrap().clips()[0].content else { panic!() };
        let tick_of = |k: CtrlKind| sequence.ctrls.iter().find(|c| c.kind == k).map(|c| c.tick);
        assert_eq!(tick_of(CtrlKind::Cc(7)), Some(150), "playback delayed the CC by 50 ticks; baked result must match");
        assert_eq!(tick_of(CtrlKind::PitchBend), Some(250));
        // Hidden by a start trim: playback ignores it, so baking leaves it alone.
        assert_eq!(tick_of(CtrlKind::Cc(1)), Some(-30));
    }

    #[test]
    fn trim_and_vca_coalesce() {
        let mut e = Engine::default();
        e.execute("track.new", &json!({"count": 2})).unwrap();
        e.execute("track.new", &json!({"kind": "vca"})).unwrap();
        let ids: Vec<TrackId> = e.session().tracks.iter().map(|t| t.id).collect();
        let (a, b, v) = (ids[0], ids[1], ids[2]);
        let s = e.session_mut();
        s.track_mut(a).unwrap().mixer.vca = Some(v.0);
        s.track_mut(b).unwrap().mixer.vca = Some(v.0);
        s.track_mut(b).unwrap().mixer.volume_db = -3.0;
        let l = s.track_mut(v).unwrap().lane_mut(&AutoParam::Volume);
        l.set_point(0, 0.0);
        l.set_point(1000, -6.0);
        e.execute("edit.select", &json!({"tracks": [v.0]})).unwrap();
        e.execute("track.coalesce_vca", &json!({})).unwrap();
        let s = e.session();
        assert!((s.track(a).unwrap().lane(&AutoParam::Volume).unwrap().value_at(1000, 0.0) + 6.0).abs() < 1e-4);
        assert!((s.track(b).unwrap().lane(&AutoParam::Volume).unwrap().value_at(500, 0.0) + 6.0).abs() < 1e-4);
        assert!(s.track(v).unwrap().lane(&AutoParam::Volume).is_none());
        // Trim.
        e.execute("edit.select", &json!({"tracks": [a.0]})).unwrap();
        e.execute("track.trim_automation_write", &json!({"start": 2000, "end": 3000, "db": -4.0})).unwrap();
        e.execute("track.coalesce_trim", &json!({})).unwrap();
        let tr = e.session().track(a).unwrap();
        assert!((tr.lane(&AutoParam::Volume).unwrap().value_at(2500, 0.0) + 10.0).abs() < 1e-4);
        assert!(tr.lane(&trim_param()).is_none());
    }

    #[test]
    fn clear_trim_automation_removes_only_trim() {
        let mut e = Engine::default();
        e.execute("track.new", &json!({"count": 2})).unwrap();
        let ids: Vec<TrackId> = e.session().tracks.iter().map(|t| t.id).collect();
        let (a, b) = (ids[0], ids[1]);
        e.execute("automation.set_point", &json!({"track": a.0, "param": "volume", "at": 0, "value": -3.0})).unwrap();
        e.execute("track.trim_automation_write", &json!({"tracks": [a.0, b.0], "start": 0, "end": 4800, "db": -12.0})).unwrap();
        let has_trim = |e: &Engine, t: TrackId| e.session().track(t).unwrap().lane(&trim_param()).is_some_and(|l| !l.points.is_empty());
        e.execute("edit.select", &json!({"tracks": [a.0]})).unwrap();
        e.execute("track.clear_trim_automation", &json!({})).unwrap();
        assert!(!has_trim(&e, a), "the selected track loses its trim");
        assert!(has_trim(&e, b), "other tracks keep theirs");
        assert_eq!(e.session().track(a).unwrap().lane(&AutoParam::Volume).unwrap().points.len(), 1);
        e.execute("track.clear_trim_automation", &json!({"tracks": [b.0]})).unwrap();
        assert!(!has_trim(&e, b), "an explicit track is cleared too");
        assert!(e.undo());
        assert!(has_trim(&e, b), "undo brings the trim back");
    }

    #[test]
    fn target_and_recent_playlists() {
        let mut e = crate::demo::demo_engine();
        e.execute("edit.select", &json!({"tracks": ["Kick"]})).unwrap();
        e.execute("track.playlist_new", &json!({})).unwrap();
        e.execute("track.designate_target_playlist", &json!({})).unwrap();
        e.execute("track.playlist_select", &json!({"index": 0})).unwrap();
        let kick = e.session().track_by_name("Kick").unwrap().id;
        for index in [json!(-1), json!("1"), json!(1.5), json!(u64::MAX)] {
            assert!(e.execute("track.designate_target_playlist", &json!({"index": index})).is_err(), "{index}");
            assert_eq!(target_playlist(e.session(), kick), Some(1), "{index} must leave the target unchanged");
        }
        e.execute("track.show_target_playlist", &json!({})).unwrap();
        assert_eq!(e.session().track_by_name("Kick").unwrap().active_playlist, 1);
        e.execute("track.toggle_recent_playlist", &json!({})).unwrap();
        assert_eq!(e.session().track_by_name("Kick").unwrap().active_playlist, 0);
        e.execute("track.toggle_recent_playlist", &json!({})).unwrap();
        assert_eq!(e.session().track_by_name("Kick").unwrap().active_playlist, 1);
        e.execute("track.playlist_select", &json!({"index": 0})).unwrap();
        e.execute("track.designate_target_playlist", &json!({"index": null})).unwrap();
        assert_eq!(target_playlist(e.session(), kick), Some(0));
    }

    fn media_preset(path: &Path, media: &Path, project: &Path) -> (Engine, TrackId, soundcraft_model::SourceId) {
        std::fs::create_dir_all(media.parent().unwrap()).unwrap();
        let buffer = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.25, -0.5, 0.75, 0.0]] };
        std::fs::write(media, craft_audio::encode(&buffer, &craft_audio::EncodeOptions::default()).unwrap()).unwrap();
        let mut e = Engine::default();
        let track = e.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Media"));
        let source = crate::io::add_source(e.session_mut(), "Tone", buffer, Some(&media.to_string_lossy()), FileFormat::Wav);
        let s = e.session_mut();
        let clip = Clip::audio(s.new_clip_id(), "Tone", source, 0, 1_200, 4);
        s.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(clip);
        let outside = Clip::audio(s.new_clip_id(), "Outside", source, 5_000, 0, 4);
        s.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(outside);
        let midi = Clip::midi(
            s.new_clip_id(),
            "Notes",
            3_000,
            480,
            soundcraft_midi::Sequence {
                notes: vec![soundcraft_midi::Note {
                    pitch: 60,
                    velocity: 100,
                    release_velocity: 64,
                    muted: false,
                    channel: 0,
                    start: 0,
                    length: 480,
                }],
                ..Default::default()
            },
        );
        s.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(midi);
        let mut lane = AutomationLane::new(AutoParam::Volume);
        lane.points.push(soundcraft_model::AutomationPoint { at: 1_200, value: -6.0 });
        s.track_mut(track).unwrap().automation.push(lane);
        e.execute("track.save_preset", &json!({"path": path.to_string_lossy(), "track": track, "media": {"start": 1_000, "end": 4_000}})).unwrap();
        e.execute("session.save_as", &json!({"path": project})).unwrap();
        (e, track, source)
    }

    #[test]
    fn a_track_preset_carries_audio_and_midi_media_after_the_source_project_is_gone() {
        let root = std::env::temp_dir().join(format!("soundcraft-preset-media-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("Media.scraftpreset");
        let project = root.join("Project");
        let (_e, _track, _source) = media_preset(&path, &project.join("Audio/Tone.wav"), &project.join("Project.scraft"));
        std::fs::remove_dir_all(&project).unwrap();

        let mut reopened = Engine::default();
        let track =
            reopened.execute("track.import_presets", &json!({"paths":[path.to_string_lossy()], "at": 5_000})).unwrap()["tracks"][0].as_u64().unwrap();
        let track = TrackId(track);
        let clips = reopened.session().track(track).unwrap().clips().iter().cloned().collect::<Vec<_>>();
        assert_eq!(
            clips.iter().map(|clip| (clip.name.as_str(), clip.start, clip.length)).collect::<Vec<_>>(),
            [("Tone", 5_000, 4), ("Notes", 6_800, 480)]
        );
        assert_eq!(clips.len(), 2, "the clip outside the saved range did not travel with the preset");
        let source = match clips[0].content {
            ClipContent::Audio { source, .. } => source,
            _ => panic!("audio"),
        };
        assert_eq!(reopened.session().pool.get(source).unwrap().buffer.channels[0], [0.25, -0.5, 0.75, 0.0]);
        assert!(matches!(clips[1].content, ClipContent::Midi { .. }), "MIDI travels with the preset");
        let lane = reopened.session().track(track).unwrap().lane(&AutoParam::Volume).unwrap();
        assert_eq!(lane.points.iter().map(|point| point.at).collect::<Vec<_>>(), [5_000], "automation keeps the media's relative origin");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn recalled_preset_media_moves_to_each_chosen_timeline_offset() {
        let root = std::env::temp_dir().join(format!("soundcraft-preset-offset-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("Offset.scraftpreset");
        let project = root.join("Project");
        let (_e, _track, _source) = media_preset(&path, &project.join("Audio/Tone.wav"), &project.join("Project.scraft"));
        let mut starts = Vec::new();
        for at in [2_000, 9_000] {
            let mut session = Engine::default();
            let track =
                session.execute("track.import_presets", &json!({"paths":[path.to_string_lossy()], "at": at})).unwrap()["tracks"][0].as_u64().unwrap();
            let clips = session.session().track(TrackId(track)).unwrap().clips().iter().collect::<Vec<_>>();
            starts.push(clips.iter().map(|clip| clip.start).collect::<Vec<_>>());
            let lane = session.session().track(TrackId(track)).unwrap().lane(&AutoParam::Volume).unwrap();
            assert_eq!(lane.points[0].at, at, "automation moves with the media");
        }
        assert_eq!(starts, [vec![2_000, 3_800], vec![9_000, 10_800]]);
        let _ = std::fs::remove_dir_all(&root);
    }
}
