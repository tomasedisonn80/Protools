//! File menu commands.
use super::{
    CommandSpec, always, bad, bool_or, clip_ids_param, has_selection, has_tracks, i64_or, position_param, range_param, str_param, track_param,
    tracks_param, tracks_required,
};

use crate::io::{Bounce, BounceFoldDown, BounceOutput, BounceSpan};
use crate::{Engine, EngineError, Result, cmd};
use serde_json::{Value, json};
use soundcraft_model::{BusId, Session, SourceId, TrackId, TrackKind};
use soundcraft_time::SampleRate;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(noundo "session.new", "New...", ["File"], Some("Cmd+N"), "{name?: 'Untitled', sample_rate?: 48000, bit_depth?: 16|24|32f, recording_format?: wav|aiff, split_mono?: false, template?: blank|demo, template_path?: saved template (inherits its format), io_profile?: SoundCraft profile file, location?: existing parent folder, create_click_track?: false, renderer_monitor_default?: profile}", always, new_session),
        cmd!(noundo "session.open", "Open Session...", ["File"], Some("Cmd+O"), "{path, playback_root?: parent folder for a new playback copy, recover_to?: new folder for safe media copies and rename report, safe_mode?: false (disable every plug-in instance after opening), writer_protection?: false (claim a synchronized writer marker)}", always, |e, p| {
            let path = str_param(p, "path").ok_or_else(|| bad("session.open", "`path` required"))?.to_string();
            #[cfg(not(target_arch = "wasm32"))]
            if crate::io::ptx::is_ptx(Path::new(&path)) {
                if p.get("playback_root").is_some() || p.get("recover_to").is_some() || bool_or(p, "writer_protection", false) {
                    return Err(bad("session.open", "Open a PTX session as a separate editable document before using SoundCraft project options."));
                }
                let report = crate::io::ptx::open(e, Path::new(&path))?;
                let missing_plugins = crate::io::missing_plugins(e.session());
                let safe_mode = bool_or(p, "safe_mode", false);
                let plugins_disabled = if safe_mode { disable_plugin_instances(e.session_mut()) } else { 0 };
                return Ok(json!({"name": e.session().name, "tracks": e.session().tracks.len(), "missing": [], "missing_plugins": missing_plugins,
                    "safe_mode": safe_mode, "plugins_disabled": plugins_disabled, "translation_report": report}));
            }
            if let Some(root) = p.get("playback_root") {
                if p.get("recover_to").is_some() {
                    return Err(bad("session.open", "Choose either playback transfer or name recovery."));
                }
                let root = root.as_str().filter(|value| !value.trim().is_empty())
                    .ok_or_else(|| bad("session.open", "`playback_root` must be a folder path"))?;
                let copied = crate::io::open_transfer_session(e, Path::new(&path), Path::new(root))?;
                let missing_plugins = crate::io::missing_plugins(e.session());
                return Ok(json!({"name": e.session().name, "tracks": e.session().tracks.len(), "missing": [], "missing_plugins": missing_plugins, "transfer_copy": copied}));
            }
            if let Some(folder) = p.get("recover_to") {
                let folder = folder.as_str().ok_or_else(|| bad("session.open", "`recover_to` must be a new folder path"))?;
                let recovery = crate::io::recovery_names::open(e, Path::new(&path), Path::new(folder))?;
                let missing_plugins = crate::io::missing_plugins(e.session());
                return Ok(json!({"name": e.session().name, "tracks": e.session().tracks.len(), "missing": [], "missing_plugins": missing_plugins, "recovery": recovery}));
            }
            let protect = bool_or(p, "writer_protection", false);
            let missing = crate::io::open_session_with_writer(e, Path::new(&path), protect)?;
            let missing_plugins = crate::io::missing_plugins(e.session());
            let safe_mode = bool_or(p, "safe_mode", false);
            let plugins_disabled = if safe_mode { disable_plugin_instances(e.session_mut()) } else { 0 };
            let io_problems = super::io_paths::diagnose(e.session(), 1024);
            if io_problems["complete"] == false {
                e.message("I/O setup has routing problems to check before playback");
            }
            let mut response = json!({"name": e.session().name, "tracks": e.session().tracks.len(), "missing": missing, "missing_plugins": missing_plugins, "io_problems": io_problems});
            if e.detached_writer_path.is_some() {
                response["writer_access"] = json!("separate_copy_required");
            } else if e.session_writer.is_some() {
                response["writer_access"] = json!("protected");
            }
            if safe_mode {
                response["safe_mode"] = json!(true);
                response["plugins_disabled"] = json!(plugins_disabled);
            }
            Ok(response)
        }),
        #[cfg(not(target_arch = "wasm32"))]
        cmd!(noundo "file.export_ptx", "Session as Pro Tools (PTX)...", ["File", "Export"], None,
        "{path} — export a supported session to a .ptx file inside a new project folder", always, |e,p| {
            let path = str_param(p, "path").ok_or_else(|| bad("file.export_ptx", "`path` required"))?;
            crate::io::ptx::export(e, Path::new(path))
        }),
        cmd!(noundo "session.cloud_backup", "Cloud Backup", ["File"], None, "{root: backup folder, enabled?: bool (omit for status)} — copies the saved project folder and its media into a local test sync root; disabling removes only the backup copy", always, cloud_backup),
        cmd!(noundo "session.install_copy_presets", "Install Presets from Session Copy", [], None, "{copy: session copy path, destination: preset profile folder}", always, install_copy_presets),
        cmd!(query "session.missing_plugins", "Missing Plug-ins", ["File"], None, "{} — lists unavailable plug-in IDs, tracks and slots", always, |e, _| {
            Ok(json!({"missing_plugins": crate::io::missing_plugins(e.session())}))
        }),
        cmd!(noundo "session.export_missing_plugins", "Export Missing Plug-ins Report…", [], None, "{path} — writes a JSON report to a new file", always, |e, p| {
            let path = str_param(p, "path").filter(|path| !path.trim().is_empty()).ok_or_else(|| bad("session.export_missing_plugins", "`path` required"))?;
            let count = crate::io::export_missing_plugins(e.session(), path)?;
            Ok(json!({"path": path, "missing_plugins": count}))
        }),
        cmd!(query "file.find_missing_audio", "Find Missing Audio…", ["File"], None,
            "{roots: [folder], source?: offline source ID} — inspect only the chosen folder trees without changing the session",
            always, |e, p| {
                let id = "file.find_missing_audio";
                let roots: Vec<std::path::PathBuf> = p.get("roots").and_then(|value| serde_json::from_value(value.clone()).ok())
                    .ok_or_else(|| bad(id, "choose folders to search"))?;
                let source = p.get("source").map(|value| value.as_u64().map(soundcraft_model::SourceId).ok_or_else(|| bad(id, "invalid audio source ID"))).transpose()?;
                let report = crate::io::MissingAudioSearch::new(e.session(), source).scan(&roots, || false)?;
                serde_json::to_value(report).map_err(|error| crate::EngineError::Io(error.to_string()))
            }
        ),
        cmd!(
            "file.confirm_audio_relink",
            "Confirm Selected Audio Link",
            [],
            None,
            "{source, path, fingerprint} — verify and link one explicitly chosen missing-audio candidate",
            always,
            |e, p| {
                let id = "file.confirm_audio_relink";
                let source = p
                    .get("source")
                    .and_then(Value::as_u64)
                    .map(soundcraft_model::SourceId)
                    .ok_or_else(|| bad(id, "choose an offline audio source"))?;
                let file = str_param(p, "path").filter(|path| !path.is_empty()).ok_or_else(|| bad(id, "choose an audio candidate"))?;
                let fingerprint = str_param(p, "fingerprint").ok_or_else(|| bad(id, "search for and inspect the candidate first"))?;
                crate::io::confirm_audio_relink(e, source, std::path::Path::new(file), fingerprint)
            }
        ),
        cmd!(
            "file.relink_audio_identity",
            "Relink Audio by Identity…",
            [],
            None,
            "{dir, source?: ID of one selected audio source} — searches one folder for the exact saved audio identity",
            always,
            |e, p| {
                let id = "file.relink_audio_identity";
                let folder = str_param(p, "dir").filter(|path| !path.trim().is_empty()).ok_or_else(|| bad(id, "choose a media folder"))?;
                let source = relink_source(e, p, id)?;
                crate::io::relink_audio_identity(e, source, std::path::Path::new(folder))
            }
        ),
        cmd!(
            "file.substitute_missing_audio",
            "Substitute Missing Audio…",
            [],
            None,
            "{path, source?: ID of one selected offline audio source} — explicitly relinks to a compatible PCM file",
            always,
            |e, p| {
                let id = "file.substitute_missing_audio";
                let file = str_param(p, "path").filter(|path| !path.trim().is_empty()).ok_or_else(|| bad(id, "choose a substitute audio file"))?;
                let source = relink_source(e, p, id)?;
                crate::io::substitute_missing_audio(e, source, std::path::Path::new(file))
            }
        ),
        cmd!(
            "file.collect_audio_source",
            "Copy Audio Source into Project",
            [],
            None,
            "{source?: ID of one selected external PCM source} — collect the original media under Audio Files; save the new link with the session",
            always,
            |e, p| {
                let source = relink_source(e, p, "file.collect_audio_source")?;
                crate::io::collect_audio_source(e, source)
            }
        ),
        cmd!(noundo "session.close", "Close Session", ["File"], Some("Cmd+Shift+W"), "{}", always, |e, _| {
            let cleanup = e.session().edit.flag("options.cleanup_empty_support_folders");
            crate::io::cleanup_empty_support_folders(e.path.as_deref().map(Path::new), cleanup);
            e.replace_session(Session::default());
            e.path = None;
            Ok(json!({}))
        }),
        cmd!(noundo "session.save", "Save Session", ["File"], Some("Cmd+S"), "{path?, replace?: false}", always, |e, p| {
            let path = str_param(p, "path").map(str::to_string).or_else(|| e.path.clone()).ok_or_else(|| bad("session.save", "no path yet: pass `path` (Save As)"))?;
            refuse_replacing(e, "session.save", &crate::io::session_file(&path), p)?;
            crate::window_layouts::store(e, "session.save", p.get("window_configurations"))?;
            let written = crate::io::save_session_with_import_jobs(e, &path, p.get("pending_audio_imports"))?;
            Ok(json!({"path": path, "audio_files_written": written}))
        }),
        cmd!(noundo "session.save_as", "Save Session As...", ["File"], Some("Cmd+Shift+S"), "{path, replace?: false}", always, |e, p| {
            let path = str_param(p, "path").ok_or_else(|| bad("session.save_as", "`path` required"))?.to_string();
            refuse_replacing(e, "session.save_as", &crate::io::session_file(&path), p)?;
            crate::window_layouts::store(e, "session.save_as", p.get("window_configurations"))?;
            let written = crate::io::save_session_with_import_jobs(e, &path, p.get("pending_audio_imports"))?;
            Ok(json!({"path": path, "audio_files_written": written}))
        }),
        cmd!(noundo "session.save_copy", "Save Session Copy In...", ["File"], None, "{path, replace?: false, start?, end? or length? (copies only that range at original positions), active_playlists_only?: false (omit inactive playlists and unused media), compact_handles_ms?: number (copy used audio with this much trim padding on each side), omit_elastic_renders?: false (rebuild reproducible Warp audio on open), include_picture?: false, include_sketch?: false, preset_files?: [profile preset files to package with the copy], preserve_folders?: false, sample_rate?: integer Hz (defaults to session rate), format?: wav|aiff (enables conversion), bit_depth?: 16|24|32f (default: session depth), dither?: true (integer audio only)}", always, save_session_copy),
        cmd!(noundo "session.save_template", "Save As Template...", ["File"], None, "{path, replace?: false, include_media?: false}", always, |e, p| {
            let path = str_param(p, "path").ok_or_else(|| bad("session.save_template", "`path` required"))?.to_string();
            let file = crate::io::session_file(&path);
            refuse_replacing(e, "session.save_template", &file, p)?;
            if bool_or(p, "include_media", false) {
                let options = crate::io::PortableSessionOptions { replace: bool_or(p, "replace", false), pictures: true, ..Default::default() };
                let saved = crate::io::save_portable_session(e, &path, options)?;
                return Ok(json!({"path": saved.path}));
            }
            let mut s = e.session().clone();
            for t in &mut s.tracks { for pl in &mut t.playlists { pl.clips.clear() } }
            s.sources.clear();
            s.edit.values.retain(|key, _| !key.starts_with(soundcraft_model::source_timestamp::USER_TIMESTAMP_PREFIX));
            crate::io::split_source::clear(&mut s);
            crate::io::native_source::clear(&mut s);
            s.videos.clear();
            s.midi_originals.clear();
            s.room_tone = None;
            s.edit.selected_clips.clear();
            s.edit.selected_sources.clear();
            let text = s.to_json().map_err(|err| EngineError::Io(err.to_string()))?;
            // A template too large to open is not saved (#892).
            crate::io::session_size(file.display(), text.len() as u64, true)?;
            if cfg!(target_arch = "wasm32") {
                crate::io::write_file(&file.to_string_lossy(), text.as_bytes())?;
            } else {
                let _writer = crate::io::session_writer::for_save(&file, None)?;
                crate::io::replace_file(&file.with_extension("scraft.tmp"), &file, text.as_bytes())?;
            }
            Ok(json!({"path": file}))
        }),
        cmd!(noundo "session.revert", "Revert Session to Saved...", ["File"], None, "{}", |e| if e.path.is_some() { Ok(()) } else { Err("the session has not been saved".into()) }, |e, _| {
            let path = e.path.clone().ok_or_else(|| bad("session.revert", "the session has not been saved"))?;
            crate::io::open_session(e, &path)?;
            Ok(json!({}))
        }),
        cmd!(
            "file.import_audio",
            "Audio...",
            ["File", "Import"],
            Some("Cmd+Shift+I"),
            "{path | paths: [..], track?: target track, at?: position, source_offset?: nonnegative samples after resampling, new_tracks?: true (false uses `track` or the selected audio track), preserve_native?: false (same-rate PCM WAV/AIFF), transfer_only?: false (store audio in the project without an external link), adopt_loop_tempo?: false (first tagged loop in an empty session), conform_loop_tempo?: false (stretch tagged loops to the session tempo), resample_quality?: high|fast (default high), reinterpret_sample_rate?: false (keep decoded frames at the session rate), align_end?: bool (default follows Options), convert_to_bwf?: false (write a Broadcast Wave copy on save), convert_bit_depth?: false (use session PCM precision), dither?: true (when reducing precision)} — supports single-track PCM MXF as decoded audio",
            always,
            import_audio
        ),
        cmd!(
            "file.import_cd_track",
            "Audio CD Track...",
            ["File", "Import"],
            None,
            "{path: CUE sheet for a stereo PCM WAV image, number: 1..99, track?: destination audio track, at?}",
            always,
            |e, p| {
                let id = "file.import_cd_track";
                let path = str_param(p, "path").ok_or_else(|| bad(id, "`path` is required"))?;
                let number = p
                    .get("number")
                    .and_then(Value::as_u64)
                    .filter(|number| (1..=99).contains(number))
                    .ok_or_else(|| bad(id, "choose CD track 1 through 99"))?;
                let at = position_param(e, id, p, "at")?.unwrap_or(e.session().edit.selection.start).max(0);
                let track = track_param(e, id, p, "track")?;
                crate::io::import_cd_track(e, std::path::Path::new(path), number as u8, at, track)
            }
        ),
        cmd!(
            "file.import_midi",
            "MIDI...",
            ["File", "Import"],
            Some("Cmd+Alt+I"),
            "{path, at?, tempo_map?: true, split_channels?: false (format 0), track_kind?: instrument|midi|clip_list (default instrument), key_signatures?: false, markers?: false}",
            always,
            |e, p| {
                let path = str_param(p, "path").ok_or_else(|| bad("file.import_midi", "`path` required"))?.to_string();
                let at = position_param(e, "file.import_midi", p, "at")?.unwrap_or(0);
                use crate::io::MidiImportDestination;
                let destination = match p.get("track_kind").map(Value::as_str) {
                    None | Some(Some("instrument")) => MidiImportDestination::Instrument,
                    Some(Some("midi")) => MidiImportDestination::Midi,
                    Some(Some("clip_list")) => MidiImportDestination::ClipList,
                    _ => return Err(bad("file.import_midi", "`track_kind` must be instrument, midi or clip_list")),
                };
                let bytes = crate::io::read_file(&path)?;
                let options = crate::io::MidiImportOptions {
                    split_channels: bool_or(p, "split_channels", false),
                    destination,
                    key_signatures: bool_or(p, "key_signatures", false),
                    markers: bool_or(p, "markers", false),
                };
                let imported = crate::io::import_midi(e, &bytes, at, bool_or(p, "tempo_map", true), options)?;
                let mut result = json!({"tracks": imported.tracks});
                if destination == MidiImportDestination::ClipList {
                    result["clips"] = json!(imported.clips);
                }
                if options.markers {
                    result["markers"] = json!(imported.markers);
                }
                if imported.sysex_packets > 0 {
                    result["sysex_packets"] = json!(imported.sysex_packets);
                    result["warnings"] = json!(["SysEx packets are retained for session saves and MIDI export; SysEx playback is not supported."]);
                }
                Ok(result)
            }
        ),
        cmd!(
            "file.import_video",
            "Video...",
            ["File", "Import"],
            Some("Cmd+Ctrl+I"),
            "{path or paths: [file, ...], at?, gap?: samples or {seconds}, movie_timecode?: false (single movie, replaces at), replace_playlist?: false (requires track, picture only), track?: video track ID or name, import_audio?: true} — imports picture in supplied order or places a single picture at its embedded timecode",
            always,
            import_video
        ),
        cmd!(
            "session.bounce_folder",
            "Default Project Bounce Folder",
            [],
            None,
            "{folder?: relative path (empty clears)} — edits the current session's default bounce folder",
            always,
            super::bounce_destination::configure
        ),
        cmd!(noundo "file.bounce_mix", "Bounce Mix...", ["File"], Some("Cmd+Alt+B"), "{path? (uses the saved default project folder when omitted), preset?: name (defaults overridden by explicit settings), format?: wav|aiff|flac|mp3|m4a, aac_rate?: {mode: default|constant|quality, kbps? | percent?}, mp3_rate?: same shape (CBR or quality preset), bit_depth?: 16|24|32f, sample_rate?: integer Hz (default: session rate), start?, end?, source?: main|bus name|bus ID, sources?: [{name, source}] (replaces source), interleave_stems?: false (pack named mixes into one Broadcast Wave), split_mono?: false (write L and R as separate mono files), realtime?: false (clocked desktop playback-mode bounce), normalize?: false, dither?: true, fold_down?: stereo|mono, pad_to_frame?: false (silence to the containing session timecode frames), companion_mp3?: false (also encode the lossless mix as MP3)}", always, bounce),
        cmd!(noundo "file.bounce_movie", "Bounce Movie...", ["File"], None,
            "{path: .mov file, start?, end?, picture?: true, source_picture?: false, burn_timecode?: false, picture_codec?: mjpeg|h264, picture_bitrate?: kbit/s (H.264 target), color_space?: rec709_limited|rec709_full, sources?: [main|bus name|bus ID, ...] in stream order, source?: single mix, timecode?: true, audio?: pcm|aac (default pcm), replace?: false}", always, bounce_movie),
        cmd!(noundo "file.bounce_stems", "Bounce Stems...", [], None, "{dir, format?: wav|aiff|flac, bit_depth?: 16|24|32f, start?, end?, dither?: true, fold_down?: stereo}", has_tracks, |e, p| {
            let dir = str_param(p, "dir").ok_or_else(|| bad("file.bounce_stems", "`dir` required"))?.to_string();
            let r = range_param(e, "file.bounce_stems", p)?;
            let r = if r.is_empty() { soundcraft_time::Range::new(0, e.session().content_end().max(1)) } else { r };
            let format_name = match p.get("format") {
                None => "wav",
                Some(value) => value.as_str().ok_or_else(|| bad("file.bounce_stems", "`format` must be a string"))?,
            };
            let format = craft_audio::encode_format_for(format_name).ok_or_else(|| {
                let supported = craft_audio::ENCODE_EXTENSIONS.join(", ");
                bad("file.bounce_stems", format!("cannot write `{format_name}` files (supported: {supported})"))
            })?;
            let bit_depth = match p.get("bit_depth").map(|b| b.to_string().trim_matches('"').to_string()).as_deref() {
                Some("16") => craft_audio::BitDepth::Int16,
                Some("32") | Some("32f") => craft_audio::BitDepth::Float32,
                _ => craft_audio::BitDepth::Int24,
            };
            let fold = fold_down_param(p, "file.bounce_stems")? == BounceFoldDown::Stereo;
            let files = crate::io::bounce_stems_with(e, &dir, r, &craft_audio::EncodeOptions::new(format).with_bit_depth(bit_depth).with_dither(bool_or(p, "dither", true)), fold)?;
            Ok(json!({"files": files}))
        }),
        cmd!(noundo "file.export_mxf_audio", "PCM MXF Audio...", ["File", "Export"], None,
        "{path, start?, end?, source?: main|bus name|bus ID} — render 48 kHz 24-bit OP-Atom PCM with session timecode", always, |e, p| {
            let id = "file.export_mxf_audio";
            let path = str_param(p, "path").ok_or_else(|| bad(id, "`path` required"))?;
            let selected = range_param(e, id, p)?;
            let range = if selected.is_empty() { soundcraft_time::Range::new(0, e.session().content_end()) } else { selected };
            let source = resolve_bounce_bus(e.session(), id, p.get("source"))?;
            crate::io::mxf_export::export(e.session(), Path::new(path), source, range)
        }),
        cmd!(noundo "file.export_midi", "MIDI...", ["File", "Export"], None, "{path, tracks?, format?: 0|1 (default 1)}", always, |e, p| {
            let path = str_param(p, "path").ok_or_else(|| bad("file.export_midi", "`path` required"))?.to_string();
            let only = if p.get("tracks").is_some() || p.get("track").is_some() { Some(tracks_param(e, "file.export_midi", p)?) } else { None };
            let format = match p.get("format").map(Value::as_u64) {
                Some(Some(0)) => 0,
                Some(Some(1)) | None => 1,
                _ => return Err(bad("file.export_midi", "`format` must be 0 or 1")),
            };
            let bytes = crate::io::export_midi_with_format(e, only.as_deref(), format)?;
            crate::io::write_file(&path, &bytes)?;
            Ok(json!({"path": path, "bytes": bytes.len()}))
        }),
        cmd!(
            noundo "file.export_session_text",
            "Session Info as Text...",
            ["File", "Export"],
            None,
            "{path?, replace?: false, tracks?: [id|name, ...], track?: id|name, include_files?: true, include_edits?: true, include_markers?: true, include_plugins?: false, timecode_subframes?: false, include_user_timestamps?: false}",
            always,
            export_session_text
        ),
        cmd!(noundo "file.export_clips", "Export Clips as Files...", [], Some("Cmd+Shift+K"), "{dir, clips?, format?: wav, sample_rate?: session_rate, bit_depth?: 16|24|32f (default 24), dither?: false (integer audio only)}", always, |e, p| {
            let dir = str_param(p, "dir").ok_or_else(|| bad("file.export_clips", "`dir` required"))?.to_string();
            let ids = clip_ids_param(e, p);
            if ids.is_empty() {
                return Err(bad("file.export_clips", "no clips selected"));
            }
            let format_name = match p.get("format") {
                None => "wav",
                Some(value) => value.as_str().ok_or_else(|| bad("file.export_clips", "`format` must be a string"))?,
            };
            let format = craft_audio::encode_format_for(format_name)
                .ok_or_else(|| bad("file.export_clips", format!("cannot write `{format_name}` files")))?;
            let source_rate = e.session().sample_rate.hz();
            let rate = match p.get("sample_rate") {
                None => source_rate,
                Some(value) => value.as_u64().and_then(|hz| u32::try_from(hz).ok()).and_then(|hz| SampleRate::new(hz).ok())
                    .map(SampleRate::hz).ok_or_else(|| bad("file.export_clips", "`sample_rate` must be an integer from 8000 to 768000 Hz"))?,
            };
            let mut options = craft_audio::EncodeOptions::new(format);
            if let Some(value) = p.get("bit_depth") {
                let depth = value.as_str().and_then(crate::io::CommitPrecision::parse)
                    .or_else(|| value.as_u64().and_then(|bits| match bits {
                        16 => Some(crate::io::CommitPrecision::Int16),
                        24 => Some(crate::io::CommitPrecision::Int24),
                        _ => None,
                    }))
                    .ok_or_else(|| bad("file.export_clips", "`bit_depth` must be 16, 24 or 32f"))?;
                options = options.with_bit_depth(depth.bit_depth());
            }
            let dither = p.get("dither").map_or(Ok(false), |value| {
                value.as_bool().ok_or_else(|| bad("file.export_clips", "`dither` must be a boolean"))
            })?;
            options.dither = dither && !format.is_lossy() && options.bit_depth != craft_audio::BitDepth::Float32;
            for (t, c) in ids.iter().filter_map(|id| e.session().find_clip(*id)) {
                let channels = e.session().track(t).map_or(1, |track| track.channels().max(1));
                let limit = crate::io::render_limit(channels);
                crate::io::refuse_longer(e.session(), "file.export_clips", &c.name, "export", c.length, limit)?;
                let frames = soundcraft_dsp::offline::resampled_frames(c.length.max(0) as u64, source_rate, rate);
                let converted_limit = limit.min(soundcraft_dsp::offline::MAX_OFFLINE_SAMPLES);
                if rate != source_rate && frames > converted_limit as u64 {
                    return Err(bad("file.export_clips", format!("{} exceeds the export size limit at {rate} Hz", c.name)));
                }
                options.check(rate, channels as u16).map_err(|error| bad("file.export_clips", format!("{}: {error}", c.name)))?;
            }
            let n = crate::io::export_clips_with(e, &ids, &dir, &options, rate)?;
            Ok(json!({"written": n, "dir": dir}))
        }),
        cmd!(noundo "file.export_selected_tracks_as_session", "Selected Tracks as New Session...", ["File", "Export"], None, "{path, tracks?, replace?: false}", has_selection, |e, p| {
            let path = str_param(p, "path").ok_or_else(|| bad("file.export_selected_tracks_as_session", "`path` required"))?.to_string();
            refuse_replacing(e, "file.export_selected_tracks_as_session", &crate::io::session_file(&path), p)?;
            let keep = tracks_required(e, "file.export_selected_tracks_as_session", p)?;
            let mut s = e.session().clone();
            s.tracks.retain(|t| keep.contains(&t.id) || t.kind == soundcraft_model::TrackKind::Master);
            let mut tmp = crate::Engine::new(s);
            crate::io::save_session(&mut tmp, &path)?;
            Ok(json!({"path": path}))
        }),
        cmd!(noundo "file.prepare_score_handoff", "Prepare MusicXML for Handoff", [], None, "{path, tracks?}", always, |e, p| {
            write_score(e, p, "file.prepare_score_handoff", false)
        }),
        cmd!(noundo "file.export_sibelius", "MusicXML...", ["File", "Export"], None, "{path, tracks?} — MIDI tracks as MusicXML (.musicxml)", always, |e, p| {
            write_score(e, p, "file.export_sibelius", false)
        }),
        cmd!(noundo "file.send_to_sibelius", "MusicXML", ["File", "Send To..."], None, "{path?, tracks?} — writes MusicXML for a notation program (to the temp folder when no `path`)", always, |e, p| {
            write_score(e, p, "file.send_to_sibelius", false)
        }),
        cmd!(noundo "file.print_score", "Print Score...", ["File"], Some("Cmd+P"), "{path?, tracks?} — engraves the MIDI tracks as a printable SVG page", always, |e, p| {
            write_score(e, p, "file.print_score", true)
        }),
        cmd!(
            "file.score_setup",
            "Score Setup...",
            ["File"],
            None,
            "{title?, composer?, bars_per_system?: 1..16, show_track_names?: bool, show_editor_title?: bool, show_editor_composer?: bool, paper_size?: automatic|a4|letter, orientation?: portrait|landscape, margins_mm?: {top?, bottom?, left?, right?}, staff_height_mm?: number (0 fits the page), staff_gap_mm?: number, system_gap_mm?: number (0 uses default spacing), units?: mm|in, display_grid?: source|1/16|1/8|1/4|1/2} — returns the current setup",
            always,
            score_setup
        ),
        cmd!(
            "file.score_final_bar",
            "Show Final Double Bar",
            [],
            None,
            "{show?: bool} — end the Score Editor at the last occupied measure",
            always,
            score_final_bar
        ),
        cmd!(
            "file.score_display_grid",
            "Score Display Grid",
            [],
            None,
            "{track, grid?: inherit|source|1/16|1/8|1/4|1/2} — returns the effective grid and per-track override",
            always,
            score_display_grid
        ),
        cmd!(
            "file.score_clef",
            "Written Score Clef",
            [],
            None,
            "{track, clef?: automatic|treble|bass} — written clef for a MIDI part",
            always,
            score_clef
        ),
        cmd!(
            "file.score_staff_split",
            "Grand Staff Split",
            [],
            None,
            "{track, split?: written MIDI pitch 0..127 or null for the default}",
            always,
            score_staff_split
        ),
        cmd!(
            "file.score_transposition",
            "Written Score Transposition",
            [],
            None,
            "{track, transposition?: concert|bb|eb|f} — written pitch only",
            always,
            score_transposition
        ),
        cmd!("file.score_overlap", "Engrave Note Overlaps", [], None, "{track, mode?: tie|truncate}", always, |e, p| {
            let id = "file.score_overlap";
            let track = track_param(e, id, p, "track")?
                .filter(|&track| e.session().track(track).is_some_and(|part| part.kind.is_midi()))
                .ok_or_else(|| bad(id, "choose a MIDI or instrument track"))?;
            let mode = match p.get("mode") {
                None => crate::score::OverlapNotation::for_track(e.session(), track),
                Some(value) => {
                    value.as_str().and_then(crate::score::OverlapNotation::parse).ok_or_else(|| bad(id, "mode must be tie or truncate"))?
                }
            };
            if mode != crate::score::OverlapNotation::for_track(e.session(), track) {
                mode.store(e.session_mut(), track);
            }
            Ok(json!({"track": track.0, "mode": mode.id()}))
        }),
        cmd!(noundo "file.export_clip_groups", "Export Clip Groups...", [], None, "{path, clips?, reference_media?: false} — writes a .scgrp with audio copies or references to existing media", always, |e, p| {
            let path = str_param(p, "path").ok_or_else(|| bad("file.export_clip_groups", "`path` required"))?.to_string();
            let ids = clip_ids_param(e, p);
            let n = if bool_or(p, "reference_media", false) {
                crate::clip_group_file::export_with_media_mode(e, &ids, &path, true)?
            } else {
                crate::clip_group_file::export(e, &ids, &path)?
            };
            Ok(json!({"path": path, "clips": n}))
        }),
        cmd!(
            "file.import_clip_groups",
            "Clip Groups...",
            ["File", "Import"],
            None,
            "{path, track?: first target track, at?, clip_list_only?: false}",
            always,
            |e, p| {
                let id = "file.import_clip_groups";
                let path = str_param(p, "path").ok_or_else(|| bad(id, "`path` required"))?.to_string();
                let clip_list_only = p
                    .get("clip_list_only")
                    .map_or(Ok(false), |value| value.as_bool().ok_or_else(|| bad(id, "`clip_list_only` must be a boolean")))?;
                if clip_list_only {
                    return crate::clip_group_file::import_reusable(e, &path);
                }
                let at = position_param(e, id, p, "at")?.unwrap_or(e.session().edit.selection.start).max(0);
                let first = tracks_param(e, id, p)?.first().copied();
                let placed = crate::clip_group_file::import(e, &path, first, at)?;
                e.session_mut().edit.selected_clips.clone_from(&placed);
                Ok(json!({"clips": placed.iter().map(|c| c.0).collect::<Vec<_>>()}))
            }
        ),
        cmd!(query "file.get_info", "Get Info...", ["File"], None, "{}", always, |e, _| Ok(crate::inspect::session(e, false))),
        cmd!(
            "session.set_metadata",
            "Edit Session Metadata",
            [],
            None,
            "{title?, artists?: [name, ...], contributors?: [name, ...], recording_location?, comments?}",
            always,
            set_metadata
        ),
        cmd!(noundo "app.quit", "Quit", [], Some("Cmd+Q"), "{}", always, |_, _| Ok(json!({"quit": true}))),
    ]
}

/// Writing a session over an existing file needs `replace: true` (see `io::replaces`).
fn import_video(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "file.import_video";
    use crate::io::{VideoImportOptions, import_video_with_options, read_file};

    let mut at = position_param(e, ID, p, "at")?.unwrap_or(0).max(0);
    let mut destination = track_param(e, ID, p, "track")?;
    let replace_playlist = match p.get("replace_playlist") {
        None => false,
        Some(value) => value.as_bool().ok_or_else(|| bad(ID, "`replace_playlist` must be a boolean"))?,
    };
    let import_audio = match p.get("import_audio") {
        None => !replace_playlist,
        Some(value) => value.as_bool().ok_or_else(|| bad(ID, "`import_audio` must be a boolean"))?,
    };
    if replace_playlist && import_audio {
        return Err(bad(ID, "picture playlist replacement imports picture only"));
    }
    let replacement = if replace_playlist {
        Some(destination.ok_or_else(|| bad(ID, "choose the Video track whose active playlist you want to replace"))?)
    } else {
        None
    };
    let movie_timecode = match p.get("movie_timecode") {
        None => false,
        Some(value) => value.as_bool().ok_or_else(|| bad(ID, "`movie_timecode` must be a boolean"))?,
    };
    if movie_timecode && (p.get("at").is_some() || p.get("paths").is_some()) {
        return Err(bad(ID, "movie timecode placement requires one movie and cannot be combined with an explicit timeline position"));
    }
    let Some(paths) = p.get("paths") else {
        let path = str_param(p, "path").ok_or_else(|| bad(ID, "`path` required"))?;
        let bytes = read_file(path)?;
        if let Some(track) = replacement {
            clear_active_picture_playlist(e, track)?;
        }
        return import_video_with_options(
            e,
            path,
            bytes,
            VideoImportOptions { at, destination, import_audio, require_picture: replace_playlist, movie_timecode },
        );
    };
    if p.get("path").is_some() {
        return Err(bad(ID, "supply either `path` or `paths`"));
    }
    let paths = paths.as_array().filter(|paths| !paths.is_empty()).ok_or_else(|| bad(ID, "`paths` must contain at least one movie path"))?;
    let gap = position_param(e, ID, p, "gap")?.unwrap_or(0);
    if gap < 0 {
        return Err(bad(ID, "the gap between pictures cannot be negative"));
    }

    let mut imports = Vec::with_capacity(paths.len());
    // Run within a single command so a later unreadable file or collision restores the original edit.
    let original_messages = e.messages.clone();
    let result = (|| {
        if let Some(track) = replacement {
            clear_active_picture_playlist(e, track)?;
        }
        for (index, path) in paths.iter().enumerate() {
            let path = path.as_str().filter(|path| !path.is_empty()).ok_or_else(|| bad(ID, "each movie path must be a nonempty string"))?;
            let result = import_video_with_options(
                e,
                path,
                read_file(path)?,
                VideoImportOptions { at, destination, import_audio, require_picture: true, movie_timecode: false },
            )?;
            let video = &result["video"];
            destination = video["track"].as_u64().map(TrackId);
            if index + 1 < paths.len() {
                let length = video["length"].as_i64().ok_or_else(|| bad(ID, "the picture duration could not be resolved"))?;
                at = at.saturating_add(length).saturating_add(gap);
            }
            imports.push(result);
        }
        Ok(json!({"imports": imports}))
    })();
    if result.is_err() {
        e.messages = original_messages;
    }
    result
}

fn clear_active_picture_playlist(e: &mut Engine, track: TrackId) -> Result<()> {
    const ID: &str = "file.import_video";
    let s = e.session();
    let destination = s.track(track).filter(|track| track.kind == TrackKind::Video).ok_or_else(|| bad(ID, "choose a Video track to replace"))?;
    let active = destination.playlist().ok_or_else(|| bad(ID, "the destination has no active picture playlist"))?;
    if cmd::video_edit_locked(s, track) || active.clips.iter().any(|clip| clip.edit_locked || clip.time_locked) {
        return Err(bad(ID, "unlock picture edits before replacing the active playlist"));
    }
    let removed: std::collections::HashSet<_> = active.clips.iter().map(|clip| clip.id).collect();
    if !removed.is_empty() {
        let s = e.session_mut();
        if let Some(playlist) = s.track_mut(track).and_then(|track| track.playlist_mut()) {
            playlist.clips.clear();
        }
        s.edit.selected_clips.retain(|clip| !removed.contains(clip));
    }
    Ok(())
}

fn refuse_replacing(e: &Engine, id: &str, file: &std::path::Path, p: &Value) -> Result<()> {
    // First, so a path outside the write root is refused as such and never reported as existing.
    crate::file_access::check_write(file).map_err(EngineError::Io)?;
    if matches!(id, "session.save" | "session.save_as" | "session.save_copy" | "session.save_template" | "file.export_selected_tracks_as_session") {
        e.refuse_detached_writer_path(file)?;
    }
    if crate::io::replaces(e, id, file) && !bool_or(p, "replace", false) {
        return Err(bad(id, format!("{} already exists: pass `replace: true` to replace it", file.display())));
    }
    Ok(())
}

fn export_session_text(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "file.export_session_text";
    if p.get("tracks").is_some_and(|tracks| !tracks.is_array()) {
        return Err(bad(id, "`tracks` must be a list of track IDs or names"));
    }
    let tracks = (p.get("tracks").is_some() || p.get("track").is_some()).then(|| tracks_param(e, id, p)).transpose()?;
    let include = |key, default| -> Result<bool> {
        p.get(key).map_or(Ok(default), |value| value.as_bool().ok_or_else(|| bad(id, format!("`{key}` must be a boolean"))))
    };
    let options = crate::inspect::SessionTextOptions {
        tracks: tracks.as_deref(),
        files: include("include_files", true)?,
        edits: include("include_edits", true)?,
        markers: include("include_markers", true)?,
        plugins: include("include_plugins", false)?,
        timecode_subframes: include("timecode_subframes", false)?,
        user_timestamps: include("include_user_timestamps", false)?,
    };
    let path = str_param(p, "path");
    if let Some(path) = path {
        refuse_replacing(e, id, std::path::Path::new(path), p)?;
    }
    let text = crate::inspect::session_text_with(e, &options);
    if let Some(path) = path {
        crate::io::write_file(path, text.as_bytes())?;
    }
    Ok(json!({"text": text}))
}

fn relink_source(engine: &Engine, params: &Value, command: &str) -> Result<SourceId> {
    match params.get("source") {
        Some(value) => value.as_u64().map(SourceId).ok_or_else(|| bad(command, "`source` must be an audio source ID")),
        None => match engine.session().edit.selected_sources.as_slice() {
            [source] => Ok(*source),
            _ => Err(bad(command, "select one audio source in the Clip List")),
        },
    }
}

/// Copy the preset bundle shipped with a session copy into a clean profile directory.
fn install_copy_presets(_: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "session.install_copy_presets";
    let copy = crate::io::session_file(str_param(p, "copy").ok_or_else(|| bad(ID, "`copy` required"))?);
    let bundle = copy.parent().unwrap_or(Path::new(".")).join("Session Settings/Presets");
    let destination = PathBuf::from(str_param(p, "destination").ok_or_else(|| bad(ID, "`destination` required"))?);
    let manifest_path = bundle.join("manifest.json");
    let manifest: Value = serde_json::from_slice(
        &crate::io::read_file(&manifest_path).map_err(|error| EngineError::Io(format!("{}: {error}", manifest_path.display())))?,
    )
    .map_err(|error| EngineError::Io(format!("{}: invalid preset manifest: {error}", bundle.display())))?;
    let files = manifest["files"].as_array().ok_or_else(|| bad(ID, "the preset manifest has no file list"))?;
    crate::io::make_dir(&destination)?;
    let mut installed = Vec::new();
    for file in files {
        let name = file.as_str().ok_or_else(|| bad(ID, "the preset manifest has a non-string file name"))?;
        let name = Path::new(name).file_name().ok_or_else(|| bad(ID, "the preset manifest has an invalid file name"))?;
        copy_checked(&bundle.join(name), &destination.join(name))?;
        installed.push(name.to_string_lossy().into_owned());
    }
    Ok(json!({"destination":destination,"installed":installed}))
}

/// Local, file-backed test sync service for the cloud-backup workflow. The session's project
/// folder is the source of truth; enabling copies it under `root`, disabling removes only that copy.
fn cloud_backup(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "session.cloud_backup";
    let root = str_param(p, "root").map(PathBuf::from).ok_or_else(|| bad(ID, "`root` required"))?;
    let path = e.path.clone().ok_or_else(|| bad(ID, "save the project before enabling cloud backup"))?;
    let source = Path::new(&path).parent().ok_or_else(|| bad(ID, "the session path has no project folder"))?.to_path_buf();
    let name = crate::io::sanitize_name(&e.session().name);
    let destination = root.join(&name);
    let enabled = match p.get("enabled") {
        None => path_is_dir(&destination),
        Some(value) => value.as_bool().ok_or_else(|| bad(ID, "`enabled` must be a boolean"))?,
    };
    if p.get("enabled").is_some() {
        if enabled {
            if source == destination {
                return Err(bad(ID, "choose a backup folder outside the project folder"));
            }
            if path_exists(&destination) {
                crate::io::remove_tree_checked(&destination).map_err(|error| EngineError::Io(format!("{}: {error}", destination.display())))?;
            }
            copy_backup_folder(&source, &destination)?;
            let files = count_files(&destination);
            let manifest = json!({"schema":1,"project":name,"source":source,"files":files});
            let manifest_path = destination.join(".soundcraft-backup.json");
            crate::io::write_file(&manifest_path.to_string_lossy(), &serde_json::to_vec_pretty(&manifest).unwrap_or_default())?;
        } else if path_exists(&destination) {
            crate::io::remove_tree_checked(&destination).map_err(|error| EngineError::Io(format!("{}: {error}", destination.display())))?;
        }
    }
    Ok(
        json!({"root":root,"project":name,"remote":destination,"enabled":path_is_dir(&destination),"files":count_files(&destination),"local_path":path}),
    )
}

fn copy_checked(source: &Path, destination: &Path) -> Result<()> {
    let bytes = crate::io::read_file(source)?;
    crate::io::write_file(&destination.to_string_lossy(), &bytes)
}

fn path_kind(path: &Path) -> Option<crate::io::PathKind> {
    crate::io::path_kind(path).ok()
}

fn path_exists(path: &Path) -> bool {
    path_kind(path).is_some()
}

fn path_is_dir(path: &Path) -> bool {
    matches!(path_kind(path), Some(crate::io::PathKind::Directory))
}

fn path_is_file(path: &Path) -> bool {
    matches!(path_kind(path), Some(crate::io::PathKind::File))
}

fn copy_backup_folder(source: &Path, destination: &Path) -> Result<()> {
    crate::io::make_dir(destination)?;
    for entry in crate::io::read_dir_checked(source).map_err(|error| EngineError::Io(format!("{}: {error}", source.display())))? {
        let entry = entry.map_err(|error| EngineError::Io(error.to_string()))?;
        let from = entry.path();
        let to = destination.join(entry.file_name());
        match path_kind(&from) {
            Some(crate::io::PathKind::Directory) => copy_backup_folder(&from, &to)?,
            Some(crate::io::PathKind::File) => copy_checked(&from, &to)?,
            _ => {}
        }
    }
    Ok(())
}

fn count_files(path: &Path) -> usize {
    crate::io::read_dir_checked(path)
        .map(|entries| entries.flatten().map(|entry| if path_is_dir(&entry.path()) { count_files(&entry.path()) } else { 1 }).sum())
        .unwrap_or(0)
}

/// Safe mode keeps the document's audio and routing but stops every plug-in from loading.
fn disable_plugin_instances(s: &mut Session) -> usize {
    let mut disabled = 0;
    for track in &mut s.tracks {
        for insert in track.mixer.inserts.iter_mut().flatten() {
            if insert.active {
                insert.active = false;
                disabled += 1;
            }
        }
        if track.instrument.take().is_some() {
            disabled += 1;
        }
    }
    disabled
}

fn save_session_copy(e: &mut Engine, p: &Value) -> Result<Value> {
    use craft_audio::{BitDepth, EncodeFormat, EncodeOptions};
    use soundcraft_model::BitDepthSetting;
    let id = "session.save_copy";
    let path = str_param(p, "path").ok_or_else(|| bad(id, "`path` required"))?;
    refuse_replacing(e, id, &crate::io::session_file(path), p)?;
    let range = if ["start", "end", "length"].iter().any(|key| p.get(*key).is_some()) {
        let range = range_param(e, id, p)?;
        if range.is_empty() {
            return Err(bad(id, "the timeline range must have a duration"));
        }
        Some(range)
    } else {
        None
    };
    let audio = if let Some(format) = p.get("format") {
        let format = format
            .as_str()
            .and_then(craft_audio::encode_format_for)
            .filter(|f| matches!(f, EncodeFormat::Wav | EncodeFormat::Aiff))
            .ok_or_else(|| bad(id, "`format` must be WAV or AIFF"))?;
        let depth = match p.get("bit_depth") {
            None => match e.session().bit_depth {
                BitDepthSetting::Int16 => BitDepth::Int16,
                BitDepthSetting::Int24 => BitDepth::Int24,
                BitDepthSetting::Float32 => BitDepth::Float32,
            },
            Some(value) => match (value.as_u64(), value.as_str()) {
                (Some(16), _) | (_, Some("16")) => BitDepth::Int16,
                (Some(24), _) | (_, Some("24")) => BitDepth::Int24,
                (Some(32), _) | (_, Some("32" | "32f")) => BitDepth::Float32,
                _ => return Err(bad(id, "`bit_depth` must be 16, 24 or 32f")),
            },
        };
        let dither = p.get("dither").map(|value| value.as_bool().ok_or_else(|| bad(id, "`dither` must be a boolean"))).transpose()?.unwrap_or(true);
        Some(EncodeOptions::new(format).with_bit_depth(depth).with_dither(dither && depth != BitDepth::Float32))
    } else {
        if p.get("bit_depth").is_some() || p.get("dither").is_some() {
            return Err(bad(id, "choose `format` to convert audio"));
        }
        None
    };
    let pictures = bool_or(p, "include_picture", false);
    let include_sketch = p
        .get("include_sketch")
        .map(|value| value.as_bool().ok_or_else(|| bad(id, "`include_sketch` must be a boolean")))
        .transpose()?
        .unwrap_or(false);
    let sketch = e.sketch.clone();
    if include_sketch && sketch.is_none() {
        return Err(bad(id, "create or open a Sketch before attaching it to a session copy"));
    }
    let preset_files = p
        .get("preset_files")
        .map(|value| {
            value
                .as_array()
                .ok_or_else(|| bad(id, "`preset_files` must be an array of file paths"))?
                .iter()
                .map(|path| path.as_str().filter(|path| !path.trim().is_empty()).map(PathBuf::from))
                .collect::<Option<Vec<_>>>()
                .ok_or_else(|| bad(id, "`preset_files` must contain file paths"))
        })
        .transpose()?
        .unwrap_or_default();
    for preset in &preset_files {
        if !path_is_file(preset) {
            return Err(bad(id, format!("{}: preset file not found", preset.display())));
        }
    }
    let folders = p
        .get("preserve_folders")
        .map(|value| value.as_bool().ok_or_else(|| bad(id, "`preserve_folders` must be a boolean")))
        .transpose()?
        .unwrap_or(false);
    let active_playlists_only = p
        .get("active_playlists_only")
        .map(|value| value.as_bool().ok_or_else(|| bad(id, "`active_playlists_only` must be a boolean")))
        .transpose()?
        .unwrap_or(false);
    let compact_handles = p
        .get("compact_handles_ms")
        .map(|value| -> Result<_> {
            let ms = value
                .as_f64()
                .filter(|ms| ms.is_finite() && *ms >= 0.0)
                .ok_or_else(|| bad(id, "`compact_handles_ms` must be a nonnegative number"))?;
            Ok(e.session().sample_rate.samples(ms / 1000.0))
        })
        .transpose()?;
    let omit_elastic_renders = p
        .get("omit_elastic_renders")
        .map_or(Ok(false), |value| value.as_bool().ok_or_else(|| bad(id, "`omit_elastic_renders` must be a boolean")))?;
    let sample_rate = p
        .get("sample_rate")
        .map(|value| {
            value
                .as_u64()
                .and_then(|rate| u32::try_from(rate).ok())
                .and_then(|rate| SampleRate::new(rate).ok())
                .ok_or_else(|| bad(id, "`sample_rate` must be an integer supported sample rate"))
        })
        .transpose()?;
    let mut response = json!({"path": path});
    let portable = pictures
        || audio.is_some()
        || folders
        || range.is_some()
        || active_playlists_only
        || compact_handles.is_some()
        || sample_rate.is_some()
        || omit_elastic_renders
        || include_sketch
        || !preset_files.is_empty();
    let written = if portable {
        let options = crate::io::PortableSessionOptions {
            replace: bool_or(p, "replace", false),
            pictures,
            audio,
            preserve_folders: folders,
            range,
            active_playlists_only,
            compact_handles,
            omit_elastic_renders,
            sample_rate,
            attach_sketch: include_sketch,
        };
        let saved = crate::io::save_portable_session(e, path, options);
        match saved {
            Ok(saved) => {
                if let Some((sources, frames)) = saved.compaction {
                    response["sources_compacted"] = json!(sources);
                    response["source_frames_removed"] = json!(frames);
                }
                if omit_elastic_renders {
                    response["elastic_renders_omitted"] = json!(saved.omitted_elastic_renders);
                }
                saved.audio_files_written
            }
            Err(error) => return Err(error.into()),
        }
    } else {
        crate::io::save_session_copy(e, path)?
    };
    if include_sketch {
        let session_file = crate::io::session_file(path);
        let mut sketch_path = session_file.clone();
        sketch_path.set_extension(crate::scene_sketch::EXTENSION);
        let sketch = sketch.expect("checked above");
        let bytes = serde_json::to_vec_pretty(&sketch).map_err(|error| EngineError::Io(error.to_string()))?;
        crate::io::write_file(&sketch_path.to_string_lossy(), &bytes)?;
        response["sketch"] = json!(sketch_path);
    }
    if !preset_files.is_empty() {
        let session_file = crate::io::session_file(path);
        let folder = session_file.parent().unwrap_or(Path::new(".")).join("Session Settings/Presets");
        crate::io::make_dir(&folder)?;
        let mut names = Vec::new();
        for preset in preset_files {
            let name = preset.file_name().and_then(|name| name.to_str()).ok_or_else(|| bad(id, "preset file name is not UTF-8"))?;
            let destination = folder.join(name);
            copy_checked(&preset, &destination)?;
            names.push(name.to_string());
        }
        let manifest = json!({"schema":1,"files":names});
        let manifest_path = folder.join("manifest.json");
        crate::io::write_file(&manifest_path.to_string_lossy(), &serde_json::to_vec_pretty(&manifest).unwrap_or_default())?;
        response["preset_bundle"] = json!(folder);
    }
    if let Some(rate) = sample_rate {
        response["sample_rate"] = json!(rate.hz());
    }
    response["audio_files_written"] = json!(written);
    Ok(response)
}

fn new_session(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "session.new";
    let name = str_param(p, "name").unwrap_or("Untitled").to_string();
    let location = p.get("location").map(|value| value.as_str().ok_or_else(|| bad(id, "`location` must be a folder path"))).transpose()?;
    let template_path =
        p.get("template_path").map(|value| value.as_str().ok_or_else(|| bad(id, "`template_path` must be a file path"))).transpose()?;
    let sr = SampleRate::new(i64_or(p, "sample_rate", 48_000).clamp(0, i64::from(u32::MAX)) as u32).map_err(|err| bad(id, err.to_string()))?;
    let demo = str_param(p, "template") == Some("demo");
    let mut s = match template_path {
        Some(_) if demo => return Err(bad(id, "choose either a saved template or the demo session")),
        Some(path) => crate::io::load_session_template(path)?,
        None if demo => crate::demo::demo_session(),
        None => Session::new(name.clone(), sr),
    };
    s.name = name;
    if let Some(value) = p.get("renderer_monitor_default")
        && !soundcraft_model::renderer_monitor::Profile::is_stored(&s.edit)
    {
        let profile: soundcraft_model::renderer_monitor::Profile =
            serde_json::from_value(value.clone()).map_err(|error| bad(id, error.to_string()))?;
        if !profile.is_valid() {
            return Err(bad(id, "monitor trim values must be between -24 and 12 dB"));
        }
        profile.store(&mut s.edit);
    }
    if let Some(split) = p.get("split_mono") {
        let split = split.as_bool().ok_or_else(|| bad(id, "`split_mono` must be a boolean"))?;
        soundcraft_model::recording::set_split_mono(&mut s, split);
    }
    if let Some(format) = p.get("recording_format") {
        let format = format
            .as_str()
            .and_then(soundcraft_model::recording::RecordingFormat::parse)
            .ok_or_else(|| bad(id, "`recording_format` must be WAV or AIFF"))?;
        format.store(&mut s);
    }
    if template_path.is_none()
        && let Some(b) = p.get("bit_depth")
    {
        s.bit_depth = match b.to_string().trim_matches('"') {
            "16" => soundcraft_model::BitDepthSetting::Int16,
            "32" | "32f" => soundcraft_model::BitDepthSetting::Float32,
            _ => soundcraft_model::BitDepthSetting::Int24,
        };
    }
    if let Some(path) = p.get("io_profile") {
        let path = path.as_str().filter(|path| !path.trim().is_empty()).ok_or_else(|| bad(id, "`io_profile` must be a file path"))?;
        let profile = super::io_profiles::read(std::path::Path::new(path), id)?;
        profile.create(&mut s, !demo && template_path.is_none(), id)?;
    }
    if bool_or(p, "create_click_track", false) {
        super::track::create_routed_click(&mut s);
    }
    if let Some(location) = location {
        crate::io::create_saved_session(e, s, location)?;
    } else {
        e.replace_session(s);
        e.path = None;
    }
    Ok(json!({"name": e.session().name, "sample_rate": e.session().sample_rate.hz()}))
}

fn set_metadata(e: &mut Engine, p: &Value) -> Result<Value> {
    #[derive(serde::Deserialize)]
    struct Changes {
        title: Option<String>,
        artists: Option<Vec<String>>,
        contributors: Option<Vec<String>>,
        recording_location: Option<String>,
        comments: Option<String>,
    }
    let changes: Changes = serde_json::from_value(p.clone()).map_err(|err| bad("session.set_metadata", err.to_string()))?;
    let session = e.session();
    let previous = crate::session_metadata::SessionCredits::from_session(session);
    let credits = crate::session_metadata::SessionCredits {
        title: changes.title.unwrap_or_else(|| previous.title.clone()),
        artists: changes.artists.unwrap_or_else(|| previous.artists.clone()),
        contributors: changes.contributors.unwrap_or_else(|| previous.contributors.clone()),
        recording_location: changes.recording_location.unwrap_or_else(|| previous.recording_location.clone()),
    };
    if credits != previous {
        credits.store(e.session_mut()).map_err(|err| bad("session.set_metadata", err.to_string()))?;
    }
    if let Some(comments) = changes.comments
        && comments != e.session().comments
    {
        e.session_mut().comments = comments;
    }
    Ok(json!({"credits": credits, "comments": e.session().comments}))
}

fn import_audio(e: &mut Engine, p: &Value) -> Result<Value> {
    let mut paths: Vec<String> =
        p.get("paths").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default();
    if let Some(one) = str_param(p, "path") {
        paths.push(one.to_string());
    }
    if paths.is_empty() {
        return Err(bad("file.import_audio", "`path` or `paths` required"));
    }
    let align_end = bool_or(p, "align_end", e.session().edit.flag(super::options::ALIGN_AUDIO_IMPORT_TAIL));
    let default_position = if align_end { e.session().edit.selection.start } else { 0 };
    let at = position_param(e, "file.import_audio", p, "at")?.unwrap_or(default_position).max(0);
    let target = import_audio_target(e, p)?;
    let source_offset = p.get("source_offset").map_or(Ok(0), |value| {
        value.as_i64().filter(|offset| *offset >= 0).ok_or_else(|| bad("file.import_audio", "`source_offset` must be nonnegative samples"))
    })?;
    let conform_loop_tempo = bool_or(p, "conform_loop_tempo", false);
    let convert_to_bwf = p
        .get("convert_to_bwf")
        .map_or(Ok(false), |value| value.as_bool().ok_or_else(|| bad("file.import_audio", "`convert_to_bwf` must be a boolean")))?;
    let placement = crate::io::AudioImportPlacement { target, at, source_offset, conform_loop_tempo, align_end, convert_to_bwf };
    let preserve_native = p
        .get("preserve_native")
        .map(|value| value.as_bool().ok_or_else(|| bad("file.import_audio", "`preserve_native` must be a boolean")))
        .transpose()?
        .unwrap_or(false);
    let transfer_only = p
        .get("transfer_only")
        .map_or(Ok(false), |value| value.as_bool().ok_or_else(|| bad("file.import_audio", "`transfer_only` must be a boolean")))?;
    let mut transfer_writes = crate::io::MediaWrites::default();
    let depth_conversion = match p.get("convert_bit_depth") {
        Some(Value::Bool(true)) => {
            let dither =
                p.get("dither").map_or(Ok(true), |value| value.as_bool().ok_or_else(|| bad("file.import_audio", "`dither` must be a boolean")))?;
            Some((e.session().bit_depth, dither))
        }
        Some(Value::Bool(false)) | None => None,
        Some(_) => return Err(bad("file.import_audio", "`convert_bit_depth` must be a boolean")),
    };
    let reinterpret = p
        .get("reinterpret_sample_rate")
        .map_or(Ok(false), |value| value.as_bool().ok_or_else(|| bad("file.import_audio", "`reinterpret_sample_rate` must be a boolean")))?;
    if reinterpret && (preserve_native || conform_loop_tempo) {
        return Err(bad("file.import_audio", "Rate reinterpretation requires managed media without loop tempo conforming"));
    }
    if preserve_native && depth_conversion.is_some() {
        return Err(bad("file.import_audio", "Choose session bit depth conversion or preserving the original file"));
    }
    if preserve_native && convert_to_bwf {
        return Err(bad("file.import_audio", "Choose Broadcast Wave conversion or preserving the original file"));
    }
    let quality = match p.get("resample_quality") {
        None => crate::io::ResampleQuality::default(),
        Some(value) => value
            .as_str()
            .and_then(crate::io::ResampleQuality::parse)
            .ok_or_else(|| bad("file.import_audio", "`resample_quality` must be high or fast"))?,
    };
    let rate = e.session().sample_rate.hz();
    let mut adopt_loop_tempo = bool_or(p, "adopt_loop_tempo", false) && e.session().content_end() == 0;
    let mut out = Vec::new();
    for path in &paths {
        let name = std::path::Path::new(path).file_name().and_then(std::ffi::OsStr::to_str).unwrap_or("Audio").to_string();
        // Audio the app decoded on a worker thread (`Engine::offer_import`) is only placed here;
        // the path is checked the same way either way.
        crate::file_access::check_read(std::path::Path::new(path)).map_err(crate::EngineError::Io)?;
        let decoded = match e.take_import(std::path::Path::new(path)).filter(|decoded| {
            decoded.preserves_native() == preserve_native
                && decoded.quality == quality
                && decoded.reinterpreted == reinterpret
                && decoded.depth_conversion == depth_conversion
        }) {
            Some(decoded) => decoded,
            None => {
                let mut decoded = if reinterpret {
                    crate::io::decode_import_reinterpreted(path, rate, quality)?
                } else {
                    crate::io::decode_import_with_quality(path, rate, preserve_native, quality)?
                };
                if let Some((depth, dither)) = depth_conversion {
                    decoded.convert_depth(depth, dither);
                }
                decoded
            }
        };
        if adopt_loop_tempo && let Some(timing) = decoded.loop_timing {
            let _ = e.session_mut().tempo.set_tempo(0, timing.bpm);
            adopt_loop_tempo = false;
        }
        let imported = if transfer_only {
            crate::io::place_transfer_import(e, &name, decoded, placement, &mut transfer_writes)?
        } else {
            crate::io::place_decoded(e, &name, decoded, Some(path.as_str()), placement)?
        };
        out.push(imported);
    }
    transfer_writes.commit();
    let mut result = json!({"imported": out});
    if reinterpret {
        result["reinterpret_sample_rate"] = json!(true);
    }
    if p.get("resample_quality").is_some() {
        result["resample_quality"] = json!(quality.id());
    }
    Ok(result)
}

/// Destination for `file.import_audio`: an explicit `track` wins; otherwise `new_tracks`
/// (default true) creates a new track per file, and `new_tracks: false` uses the selected
/// audio track or errors when none is selected.
fn import_audio_target(e: &Engine, p: &Value) -> Result<Option<TrackId>> {
    if let Some(t) = track_param(e, "file.import_audio", p, "track")? {
        return Ok(Some(t));
    }
    if bool_or(p, "new_tracks", true) {
        return Ok(None);
    }
    let s = e.session();
    let selected = s.edit.selected_tracks.iter().find_map(|id| s.track(*id).filter(|t| t.kind == TrackKind::Audio).map(|t| t.id));
    selected.map(Some).ok_or_else(|| bad("file.import_audio", "`new_tracks: false` needs `track` or a selected audio track"))
}

/// An absent source is the main mix. Bus IDs disambiguate a bus named "Main" and survive renames.
pub(super) fn bounce_bus(session: &Session, source: Option<&Value>) -> Result<Option<BusId>> {
    resolve_bounce_bus(session, "file.bounce_mix", source)
}

fn resolve_bounce_bus(session: &Session, cmd: &str, source: Option<&Value>) -> Result<Option<BusId>> {
    let Some(source) = source.filter(|value| !value.is_null()) else {
        return Ok(None);
    };
    if let Some(id) = source.as_u64() {
        return session.bus(BusId(id)).map(|bus| Some(bus.id)).ok_or_else(|| bad(cmd, format!("unknown bus ID {id}")));
    }
    let name = source.as_str().ok_or_else(|| bad(cmd, "`source` must be main, a bus name or a bus ID"))?.trim();
    if name.is_empty() || name.eq_ignore_ascii_case("main") {
        return Ok(None);
    }
    session.bus_by_name(name).map(|b| Some(b.id)).ok_or_else(|| bad(cmd, format!("unknown bus `{name}`")))
}

/// Stereo folds a wider source to ITU stereo. Mono averages L/R after that fold when needed.
fn fold_down_param(p: &Value, id: &str) -> Result<BounceFoldDown> {
    let allow_mono = id == "file.bounce_mix";
    match str_param(p, "fold_down").map(str::trim) {
        None | Some("") | Some("none") => Ok(BounceFoldDown::None),
        Some(f) if f.eq_ignore_ascii_case("stereo") => Ok(BounceFoldDown::Stereo),
        Some(f) if allow_mono && f.eq_ignore_ascii_case("mono") => Ok(BounceFoldDown::Mono),
        Some(f) => {
            let choices = if allow_mono { "\"stereo\" or \"mono\"" } else { "\"stereo\"" };
            Err(bad(id, format!("unknown fold_down `{f}` (use {choices})")))
        }
    }
}

fn bounce(e: &mut Engine, p: &Value) -> Result<Value> {
    let preset = super::bounce_presets::bounce_params(e.session(), p)?;
    let p = preset.as_ref().unwrap_or(p);
    if !super::bounce_sources::interleave_stems(p)?
        && let Some(sources) = p.get("sources")
    {
        return super::bounce_sources::bounce_batch(e, p, sources).map(|batch| batch.run());
    }
    let job = build_bounce_job(e, p)?;
    if job.is_split_mono() {
        let source = super::bounce_sources::NamedBounceSource { name: job.source_name().into(), source: job.source_bus() };
        let padded = bool_or(p, "pad_to_frame", false).then(|| job.span());
        let files = super::bounce_sources::delivery_reports(source, job.run_delivery());
        return Ok(super::bounce_sources::reports_json(files, padded));
    }
    if job.has_companion() {
        let source = super::bounce_sources::NamedBounceSource { name: job.source_name().into(), source: job.source_bus() };
        let padded = bool_or(p, "pad_to_frame", false).then(|| job.span());
        let files = super::bounce_sources::delivery_reports(source, job.run_delivery());
        return Ok(super::bounce_sources::reports_json(files, padded));
    }
    let path = job.path().to_string_lossy().into_owned();
    let sample_rate = job.output_sample_rate();
    let frames = job.output_frames();
    let seconds = frames as f64 / sample_rate.as_f64();
    let span = job.span();
    let done = job.run()?;
    let mut result = json!({
        "path": path,
        "bytes": done.bytes,
        "seconds": seconds,
        "sample_rate": sample_rate.hz(),
        "frames": frames,
        "peak_db": done.peak_db,
        "lufs": done.lufs,
        "true_peak_db": done.true_peak_db,
    });
    if bool_or(p, "pad_to_frame", false) {
        result["requested_range"] = json!(span.audio);
        result["delivery_range"] = json!(span.delivery);
        result["padding"] = json!({"before_samples": span.leading(), "after_samples": span.trailing()});
    }
    Ok(result)
}

fn bounce_movie(e: &mut Engine, p: &Value) -> Result<Value> {
    let job = movie_bounce_job(e, p)?;
    let path = job.path().to_string_lossy().into_owned();
    let mut result = json!(job.run()?);
    result["path"] = json!(path);
    Ok(result)
}

/// The movie bounce for `p`, ready to render through the regular bounce progress window.
pub fn movie_bounce_job(e: &Engine, p: &Value) -> Result<crate::io::MovieBounce> {
    const CMD: &str = "file.bounce_movie";
    let path = str_param(p, "path").filter(|path| !path.trim().is_empty()).ok_or_else(|| bad(CMD, "`path` required"))?;
    let range = range_param(e, CMD, p)?;
    let picture = p.get("picture").map_or(Ok(true), |value| value.as_bool().ok_or_else(|| bad(CMD, "`picture` must be a boolean")))?;
    let source_picture =
        p.get("source_picture").map_or(Ok(false), |value| value.as_bool().ok_or_else(|| bad(CMD, "`source_picture` must be a boolean")))?;
    if source_picture && !picture {
        return Err(bad(CMD, "source picture requires picture output"));
    }
    let burn_timecode =
        p.get("burn_timecode").map_or(Ok(false), |value| value.as_bool().ok_or_else(|| bad(CMD, "`burn_timecode` must be a boolean")))?;
    let timecode = p.get("timecode").map_or(Ok(true), |value| value.as_bool().ok_or_else(|| bad(CMD, "`timecode` must be a boolean")))?;
    let replace = p.get("replace").map_or(Ok(false), |value| value.as_bool().ok_or_else(|| bad(CMD, "`replace` must be a boolean")))?;
    let codec = match p.get("audio") {
        None => crate::io::MovieAudioCodec::Pcm,
        Some(value) if value == "pcm" => crate::io::MovieAudioCodec::Pcm,
        Some(value) if value == "aac" => crate::io::MovieAudioCodec::Aac,
        _ => return Err(bad(CMD, "`audio` must be pcm or aac")),
    };
    if !replace && crate::file_access::check_write(path).is_ok() && crate::io::replaces(e, CMD, std::path::Path::new(path)) {
        return Err(bad(CMD, "the movie already exists; choose a new destination or confirm replacement"));
    }
    let sources = match p.get("sources") {
        Some(_) if p.get("source").is_some() => return Err(bad(CMD, "use `sources` or `source` alone")),
        Some(value) => {
            let values = value.as_array().ok_or_else(|| bad(CMD, "`sources` must be an ordered list of audio mixes"))?;
            if !(1..=crate::io::MAX_MOVIE_AUDIO_STREAMS).contains(&values.len()) {
                return Err(bad(CMD, "choose between one and sixteen audio mixes"));
            }
            values.iter().map(|value| resolve_bounce_bus(e.session(), CMD, Some(value))).collect::<Result<Vec<_>>>()?
        }
        None => vec![resolve_bounce_bus(e.session(), CMD, p.get("source"))?],
    };
    use crate::io::MoviePictureCodec;
    let picture_codec = match p.get("picture_codec") {
        None => MoviePictureCodec::Mjpeg,
        Some(value) if value == "mjpeg" => MoviePictureCodec::Mjpeg,
        Some(value) if value == "h264" => MoviePictureCodec::H264,
        _ => return Err(bad(CMD, "`picture_codec` must be mjpeg or h264")),
    };
    let picture_bitrate = p
        .get("picture_bitrate")
        .filter(|value| !value.is_null())
        .map(|value| {
            value.as_u64().and_then(|rate| u32::try_from(rate).ok()).ok_or_else(|| bad(CMD, "`picture_bitrate` must be a bitrate in kbit/s"))
        })
        .transpose()?;
    use crate::io::MovieColorSpace;
    let color_space = match p.get("color_space") {
        None => None,
        Some(value) if value == "rec709_limited" => Some(MovieColorSpace::Rec709Limited),
        Some(value) if value == "rec709_full" => Some(MovieColorSpace::Rec709Full),
        _ => return Err(bad(CMD, "video color space is unavailable. Choose rec709_limited or rec709_full")),
    };
    let options = crate::io::MovieBounceOptions {
        picture,
        source_picture,
        burn_timecode,
        picture_codec,
        picture_bitrate,
        color_space,
        timecode,
        replace,
        codec,
        sources,
    };
    crate::io::MovieBounce::new(e.session_arc(), std::path::Path::new(path), range, options)
}

/// The bounce `file.bounce_mix` runs for `p`, not rendered yet.
pub fn bounce_job(e: &Engine, p: &Value) -> Result<crate::io::Bounce> {
    let preset = super::bounce_presets::bounce_params(e.session(), p)?;
    let p = preset.as_ref().unwrap_or(p);
    if !super::bounce_sources::interleave_stems(p)? && p.get("sources").is_some() {
        return Err(bad("file.bounce_mix", "multiple sources require a bounce batch"));
    }
    build_bounce_job(e, p)
}

fn build_bounce_job(e: &Engine, p: &Value) -> Result<crate::io::Bounce> {
    let (plan, destination) = plan_bounce(e, p)?;
    if super::bounce_sources::interleave_stems(p)? {
        let named = p.get("sources").ok_or_else(|| bad("file.bounce_mix", "choose at least two named mix sources to pack the stems"))?;
        let sources = super::bounce_sources::parse_sources(e.session(), named)?;
        if plan.options.format != craft_audio::EncodeFormat::Wav || plan.fold != BounceFoldDown::None || plan.companion_mp3 {
            return Err(bad("file.bounce_mix", "packed stems require WAV, original channel widths, and no companion MP3"));
        }
        let layout = crate::io::PackedLayout::new(e.session(), sources.into_iter().map(|source| (source.source, source.name)))?;
        let output = BounceOutput { options: &plan.options, sample_rate: plan.rate, companion_mp3: false, realtime: plan.realtime };
        let start = || Bounce::new_packed(plan.session, &destination.path, plan.span, output, plan.normalize, layout);
        return match &destination.project {
            Some((root, folder)) => crate::io::with_project_bounce_folder(root, Path::new(folder), start),
            None => start(),
        };
    }
    plan.start(&destination.path, destination.project.as_ref(), bounce_bus(e.session(), p.get("source"))?)
}

pub(super) struct BouncePlan {
    session: Arc<Session>,
    pub span: BounceSpan,
    pub pad_to_frame: bool,
    pub options: craft_audio::EncodeOptions,
    pub rate: SampleRate,
    pub companion_mp3: bool,
    split_mono: bool,
    normalize: bool,
    realtime: bool,
    fold: BounceFoldDown,
}

impl BouncePlan {
    pub fn start(&self, path: &Path, project: Option<&(PathBuf, String)>, bus: Option<BusId>) -> Result<Bounce> {
        let output = BounceOutput { options: &self.options, sample_rate: self.rate, companion_mp3: self.companion_mp3, realtime: self.realtime };
        let start = || {
            if self.split_mono {
                Bounce::new_split_mono(Arc::clone(&self.session), path, self.span, output, bus, self.normalize)
            } else {
                Bounce::new_with_fold(Arc::clone(&self.session), path, self.span, output, bus, self.normalize, self.fold)
            }
        };
        match project {
            Some((root, folder)) => crate::io::with_project_bounce_folder(root, Path::new(folder), start),
            None => start(),
        }
    }
}

pub(super) fn plan_bounce(e: &Engine, p: &Value) -> Result<(BouncePlan, super::bounce_destination::Destination)> {
    let path = if let Some(value) = p.get("path") {
        Some(value.as_str().ok_or_else(|| bad("file.bounce_mix", "`path` must be a file path"))?)
    } else {
        None
    };
    let r = range_param(e, "file.bounce_mix", p)?;
    let r = if r.is_empty() { soundcraft_time::Range::new(0, e.session().content_end().max(1)) } else { r };
    let pad_to_frame =
        p.get("pad_to_frame").map_or(Ok(false), |value| value.as_bool().ok_or_else(|| bad("file.bounce_mix", "`pad_to_frame` must be a boolean")))?;
    let span = BounceSpan::new(r, e.session(), pad_to_frame);
    let ext = path.and_then(|path| std::path::Path::new(path).extension()).and_then(std::ffi::OsStr::to_str).unwrap_or("wav").to_ascii_lowercase();
    let format_name = str_param(p, "format").unwrap_or(ext.as_str());
    let format = craft_audio::encode_format_for(format_name).ok_or_else(|| {
        let supported = craft_audio::ENCODE_EXTENSIONS.join(", ");
        bad("file.bounce_mix", format!("cannot write `{format_name}` files (supported: {supported})"))
    })?;
    let rate = match p.get("sample_rate") {
        None => e.session().sample_rate,
        Some(value) => value
            .as_u64()
            .and_then(|hz| u32::try_from(hz).ok())
            .and_then(|hz| SampleRate::new(hz).ok())
            .ok_or_else(|| bad("file.bounce_mix", "`sample_rate` must be an integer from 8000 to 768000 Hz"))?,
    };
    if format.sample_rates().is_some_and(|rates| !rates.contains(&rate.hz())) {
        return Err(bad("file.bounce_mix", format!("{} does not support {} Hz", format.container().name(), rate.hz())));
    }
    let bit_depth = match p.get("bit_depth").map(|b| b.to_string().trim_matches('"').to_string()).as_deref() {
        Some("16") => craft_audio::BitDepth::Int16,
        Some("32") | Some("32f") => craft_audio::BitDepth::Float32,
        _ => craft_audio::BitDepth::Int24,
    };
    let is_mp3 = format == craft_audio::EncodeFormat::Mp3;
    let mut opts = craft_audio::EncodeOptions::new(format).with_bit_depth(bit_depth).with_dither(!format.is_lossy() && bool_or(p, "dither", true));
    if let Some(value) = p.get("aac_rate") {
        let rate: super::AacBounceRate = serde_json::from_value(value.clone()).map_err(|error| bad("file.bounce_mix", error.to_string()))?;
        opts.rate_control = rate.options("file.bounce_mix", format)?;
    }
    if let Some(value) = p.get("mp3_rate") {
        let setting: super::Mp3BounceRate = serde_json::from_value(value.clone()).map_err(|error| bad("file.bounce_mix", error.to_string()))?;
        opts.rate_control = setting.mp3_options("file.bounce_mix", format, rate.hz())?.or(opts.rate_control);
    }
    let normalize = bool_or(p, "normalize", false);
    let realtime =
        p.get("realtime").map_or(Ok(false), |value| value.as_bool().ok_or_else(|| bad("file.bounce_mix", "`realtime` must be a boolean")))?;
    if realtime && (cfg!(target_arch = "wasm32") || normalize || super::bounce_sources::interleave_stems(p)?) {
        return Err(bad("file.bounce_mix", "real-time bounce requires a desktop single-pass render without packed stems"));
    }
    let fold = match fold_down_param(p, "file.bounce_mix")? {
        crate::io::BounceFoldDown::None if is_mp3 => crate::io::BounceFoldDown::Stereo,
        fold => fold,
    };
    let destination = super::bounce_destination::destination(e, path, format.extension())?;
    let companion_mp3 = p
        .get("companion_mp3")
        .map_or(Ok(false), |value| value.as_bool().ok_or_else(|| bad("file.bounce_mix", "`companion_mp3` must be a boolean")))?;
    let split_mono = bool_or(p, "split_mono", false);
    if split_mono {
        if companion_mp3 {
            return Err(bad("file.bounce_mix", "split mono cannot carry a companion MP3"));
        }
        if fold == crate::io::BounceFoldDown::Mono {
            return Err(bad("file.bounce_mix", "split mono needs a stereo mix, not a mono fold-down"));
        }
        if format.is_lossy() {
            return Err(bad("file.bounce_mix", "split mono needs a lossless output format"));
        }
    }
    if companion_mp3 {
        if !super::bounce_sources::supports_companion_mp3(format) {
            return Err(bad("file.bounce_mix", "a companion MP3 needs a supported lossless output format"));
        }
        if destination.path.extension().and_then(|extension| extension.to_str()).is_some_and(|extension| extension.eq_ignore_ascii_case("mp3")) {
            return Err(bad("file.bounce_mix", "choose a lossless file name distinct from the companion MP3"));
        }
    }
    Ok((
        BouncePlan { session: e.session_arc(), span, pad_to_frame, options: opts, rate, companion_mp3, split_mono, normalize, realtime, fold },
        destination,
    ))
}

/// Write the score of the chosen MIDI tracks as MusicXML (or SVG when `svg`).
fn score_final_bar(e: &mut crate::Engine, p: &Value) -> Result<Value> {
    let flag = crate::score::EDITOR_FINAL_BAR;
    if let Some(show) = p.get("show").and_then(Value::as_bool) {
        e.session_mut().edit.set_flag(flag, show);
    }
    Ok(json!({"show": e.session().edit.flag(flag)}))
}

fn score_display_grid(e: &mut Engine, p: &Value) -> Result<Value> {
    use crate::score::WrittenRhythmGrid;

    let command = "file.score_display_grid";
    let track = track_param(e, command, p, "track")?.ok_or_else(|| bad(command, "track required"))?;
    if e.session().track(track).is_none_or(|track| !track.kind.is_midi()) {
        return Err(bad(command, "select a MIDI or instrument track"));
    }
    if let Some(value) = p.get("grid") {
        let selected = if value == "inherit" {
            None
        } else {
            Some(
                value
                    .as_str()
                    .and_then(WrittenRhythmGrid::parse)
                    .ok_or_else(|| bad(command, "grid must be inherit, source, 1/16, 1/8, 1/4 or 1/2"))?,
            )
        };
        WrittenRhythmGrid::store_track_override(e.session_mut(), track, selected);
    }
    let override_id = WrittenRhythmGrid::track_override(e.session(), track).map_or("inherit", WrittenRhythmGrid::id);
    Ok(json!({"track": track.0, "grid": WrittenRhythmGrid::for_track(e.session(), track).id(), "override": override_id}))
}

fn score_clef(e: &mut Engine, p: &Value) -> Result<Value> {
    use crate::score::WrittenClef;

    let command = "file.score_clef";
    let track = track_param(e, command, p, "track")?.ok_or_else(|| bad(command, "track required"))?;
    if e.session().track(track).is_none_or(|track| !track.kind.is_midi()) {
        return Err(bad(command, "select a MIDI or instrument track"));
    }
    if let Some(value) = p.get("clef") {
        let value = value.as_str().and_then(WrittenClef::parse).ok_or_else(|| bad(command, "clef must be automatic, treble or bass"))?;
        value.store(e.session_mut(), track);
    }
    Ok(json!({"track": track.0, "clef": WrittenClef::for_track(e.session(), track).id()}))
}

fn score_staff_split(e: &mut Engine, p: &Value) -> Result<Value> {
    let cmd = "file.score_staff_split";
    let track = track_param(e, cmd, p, "track")?
        .filter(|&id| e.session().track(id).is_some_and(|part| part.kind.is_midi()))
        .ok_or_else(|| bad(cmd, "select a MIDI or instrument track"))?;
    if let Some(split) = p.get("split") {
        let value = if split.is_null() {
            None
        } else {
            Some(split.as_u64().filter(|&value| value <= 127).ok_or_else(|| bad(cmd, "split must be a MIDI pitch from 0 to 127 or null"))? as u8)
        };
        crate::score::set_grand_staff_split(e.session_mut(), track, value);
    }
    Ok(json!({"track":track,"split":crate::score::grand_staff_split(e.session(), track)}))
}

fn score_transposition(e: &mut Engine, p: &Value) -> Result<Value> {
    use crate::score::WrittenTransposition;

    let command = "file.score_transposition";
    let track = track_param(e, command, p, "track")?.ok_or_else(|| bad(command, "track required"))?;
    if e.session().track(track).is_none_or(|track| !track.kind.is_midi()) {
        return Err(bad(command, "select a MIDI or instrument track"));
    }
    if let Some(value) = p.get("transposition") {
        let value = value.as_str().and_then(WrittenTransposition::parse).ok_or_else(|| bad(command, "transposition must be concert, bb, eb or f"))?;
        value.store(e.session_mut(), track);
    }
    Ok(json!({"track": track.0, "transposition": WrittenTransposition::for_track(e.session(), track).id()}))
}

fn score_setup(e: &mut Engine, p: &Value) -> Result<Value> {
    use crate::score::WrittenRhythmGrid;

    let mut setup = crate::score::ScoreSetup::from_session(e.session());
    let mut credits = crate::score::ScoreEditorCredits::from_session(e.session());
    let paper = score_paper(e.session(), p)?;
    let display_grid = if let Some(value) = p.get("display_grid") {
        value
            .as_str()
            .and_then(WrittenRhythmGrid::parse)
            .ok_or_else(|| bad("file.score_setup", "display_grid must be source, 1/16, 1/8, 1/4 or 1/2"))?
    } else {
        WrittenRhythmGrid::session_default(e.session())
    };
    if let Some(t) = str_param(p, "title") {
        setup.title = t.to_string();
    }
    if let Some(c) = str_param(p, "composer") {
        setup.composer = c.to_string();
    }
    if let Some(b) = p.get("bars_per_system").and_then(serde_json::Value::as_f64) {
        setup.bars_per_system = if b.is_finite() { b.clamp(1.0, 16.0) as u32 } else { 4 };
    }
    if let Some(b) = p.get("show_track_names").and_then(serde_json::Value::as_bool) {
        setup.show_track_names = b;
    }
    if let Some(show) = p.get("show_editor_title").and_then(Value::as_bool) {
        credits.show_title = show;
    }
    if let Some(show) = p.get("show_editor_composer").and_then(Value::as_bool) {
        credits.show_composer = show;
    }
    let session = e.session_mut();
    setup.store(session);
    credits.store(session);
    paper.store(session);
    display_grid.store_session_default(session);
    Ok(json!({
        "display_grid": display_grid.id(),
        "title": setup.title,
        "composer": setup.composer,
        "bars_per_system": setup.bars_per_system,
        "show_track_names": setup.show_track_names,
        "show_editor_title": credits.show_title,
        "show_editor_composer": credits.show_composer,
        "paper_size": paper.size.id(),
        "orientation": paper.orientation.id(),
        "margins_mm": {"top": paper.margins_mm.top, "bottom": paper.margins_mm.bottom, "left": paper.margins_mm.left, "right": paper.margins_mm.right},
        "staff_height_mm": paper.staff_height_mm,
        "staff_gap_mm": paper.staff_gap_mm,
        "system_gap_mm": paper.system_gap_mm,
        "units": paper.display_unit.id()
    }))
}

fn score_paper(session: &Session, p: &Value) -> Result<crate::score::ScorePaper> {
    let mut paper = crate::score::ScorePaper::from_session(session);
    if let Some(size) = p.get("paper_size") {
        paper.size = size
            .as_str()
            .and_then(crate::score::ScorePaperSize::parse)
            .ok_or_else(|| bad("file.score_setup", "paper_size must be automatic, a4 or letter"))?;
    }
    if let Some(orientation) = p.get("orientation") {
        paper.orientation = orientation
            .as_str()
            .and_then(crate::score::ScoreOrientation::parse)
            .ok_or_else(|| bad("file.score_setup", "orientation must be portrait or landscape"))?;
    }
    if let Some(unit) = p.get("units") {
        paper.display_unit =
            unit.as_str().and_then(crate::score::ScoreLengthUnit::parse).ok_or_else(|| bad("file.score_setup", "units must be mm or in"))?;
    }
    for (key, length) in
        [("staff_height_mm", &mut paper.staff_height_mm), ("staff_gap_mm", &mut paper.staff_gap_mm), ("system_gap_mm", &mut paper.system_gap_mm)]
    {
        if let Some(value) = p.get(key) {
            *length = score_length_mm(value)?;
        }
    }
    if let Some(margins) = p.get("margins_mm") {
        let margins = margins.as_object().ok_or_else(|| bad("file.score_setup", "margins_mm must contain named margins"))?;
        for (name, value) in margins {
            let field = match name.as_str() {
                "top" => &mut paper.margins_mm.top,
                "bottom" => &mut paper.margins_mm.bottom,
                "left" => &mut paper.margins_mm.left,
                "right" => &mut paper.margins_mm.right,
                _ => return Err(bad("file.score_setup", "unknown print margin")),
            };
            *field = score_length_mm(value)?;
        }
    }
    paper.printable_area_mm().map_err(|message| bad("file.score_setup", message))?;
    Ok(paper)
}

fn score_length_mm(value: &Value) -> Result<f64> {
    value
        .as_f64()
        .filter(|mm| mm.is_finite() && *mm >= 0.0)
        .ok_or_else(|| bad("file.score_setup", "print dimensions must be nonnegative millimeters"))
}

fn write_score(e: &mut Engine, p: &Value, id: &str, svg: bool) -> Result<Value> {
    let tracks = if p.get("tracks").is_some() || p.get("track").is_some() { tracks_param(e, id, p)? } else { Vec::new() };
    let parts = crate::score::layout(e.session(), &tracks);
    if parts.is_empty() {
        return Err(bad(id, "no MIDI or instrument tracks to notate"));
    }
    let setup = crate::score::ScoreSetup::from_session(e.session());
    let (text, ext) = if svg {
        let paper = crate::score::ScorePaper::from_session(e.session());
        (crate::score::print_svg(&parts, &setup, paper).map_err(|m| bad(id, m))?, "svg")
    } else {
        (crate::score::session_musicxml(e.session(), &tracks, &parts, &setup).map_err(|m| bad(id, m))?, "musicxml")
    };
    let path = match str_param(p, "path") {
        Some(p) => p.to_string(),
        None if id == "file.prepare_score_handoff" => return Err(bad(id, "`path` is required")),
        None => std::env::temp_dir().join(format!("{}.{ext}", crate::io::sanitize_name(&setup.title))).to_string_lossy().to_string(),
    };
    if id == "file.prepare_score_handoff" && !cfg!(target_arch = "wasm32") {
        crate::io::write_new_session_file(std::path::Path::new(&path), text.as_bytes())?;
    } else {
        crate::io::write_file(&path, text.as_bytes())?;
    }
    let measures = parts.iter().map(|p| p.measures.len()).max().unwrap_or(0);
    Ok(json!({"path": path, "parts": parts.len(), "measures": measures}))
}

#[cfg(test)]
mod tests;
