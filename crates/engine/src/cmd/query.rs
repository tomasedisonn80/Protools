//! Read-only queries for agents.
use super::{CommandInfo, CommandSpec, always, bad, command_specs, has_tracks, position_param, str_param, track_param};
use soundcraft_model::SessionPosition;

use crate::cmd;
use serde_json::{Value, json};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(query "session.inspect", "Inspect Session", [], None, "{detail?: summary|full}", always, |e, p| Ok(crate::inspect::session(e, str_param(p, "detail") == Some("full")))),
        cmd!(query "track.inspect", "Inspect Track", [], None, "{track}", has_tracks, |e, p| {
            let t = track_param(e, "track.inspect", p, "track")?.ok_or_else(|| bad("track.inspect", "`track` required"))?;
            crate::inspect::track(e, t).ok_or_else(|| bad("track.inspect", "no such track"))
        }),
        cmd!(query "clip.inspect", "Inspect Clip", [], None, "{clip}", always, |e, p| {
            let id = p.get("clip").and_then(Value::as_u64).ok_or_else(|| bad("clip.inspect", "`clip` id required"))?;
            crate::inspect::clip(e, soundcraft_model::ClipId(id)).ok_or_else(|| bad("clip.inspect", "no such clip"))
        }),
        cmd!(query "engine.commands", "List Commands", [], None, "{filter?}", always, |e, p| {
            let f = str_param(p, "filter").map(str::to_ascii_lowercase);
            let v: Vec<CommandInfo> = command_specs()
                .iter()
                .filter(|c| f.as_ref().is_none_or(|f| c.id.contains(f.as_str()) || c.label.to_ascii_lowercase().contains(f.as_str())))
                .map(|c| c.info(e))
                .collect();
            Ok(json!(v))
        }),
        cmd!(query "engine.history", "Undo History", ["Window"], None, "{}", always, |e, _| Ok(json!({"undo": e.undo_history(), "can_redo": e.can_redo()}))),
        cmd!(query "engine.plugins", "List Plugins", [], None, "{}", always, |_, _| {
            let v: Vec<_> = soundcraft_dsp::plugins().iter().map(|p| json!({"id": p.id, "name": p.name, "category": p.category, "instrument": p.is_instrument, "params": p.params})).collect();
            Ok(json!(v))
        }),
        cmd!(query "engine.parity", "Parity Report", [], None, "{}", always, |_, _| Ok(crate::catalog::parity_json())),
        cmd!(
            "workspace.place_catalog_placeholder",
            "Place Offline Catalog Audio",
            [],
            None,
            "{path, asset, at?, track?} — place a timed offline clip using its saved audio identity",
            always,
            |e, p| {
                let id = "workspace.place_catalog_placeholder";
                let path = str_param(p, "path").filter(|path| !path.is_empty()).ok_or_else(|| bad(id, "`path` required"))?;
                let asset = p.get("asset").and_then(Value::as_u64).ok_or_else(|| bad(id, "`asset` required"))?;
                let at = position_param(e, id, p, "at")?.unwrap_or(e.session().edit.selection.start);
                let track = track_param(e, id, p, "track")?;
                crate::io::place_catalog_placeholder(e, std::path::Path::new(path), asset, track, at)
            }
        ),
        cmd!(query "workspace.refresh_catalog_audio", "Refresh Linked Catalog Audio", [], None, "{} — restore one available offline catalog source without editing the session", always, |e, _| {
            let mut resolved = None;
            for request in crate::io::CatalogPlaceholder::pending(e.session()) {
                if let Ok(audio) = request.decode()
                    && request.publish(e, audio)
                {
                    resolved = Some(request.source.id);
                    break;
                }
            }
            Ok(json!({"resolved": resolved}))
        }),
        cmd!(noundo "workspace.catalog_create", "Create Media Catalog", [], None, "{path, name, files?: [path], offline?: [path]} — create a standalone media catalog, optionally with search results", always, |_, p| {
            let id = "workspace.catalog_create";
            let path = str_param(p, "path").filter(|path| !path.is_empty()).ok_or_else(|| bad(id, "`path` required"))?;
            let name = str_param(p, "name").ok_or_else(|| bad(id, "`name` required"))?;
            let files = |key| p.get(key).map(|value| serde_json::from_value(value.clone())
                .map_err(|_| bad(id, format!("`{key}` must be a list of paths")))).transpose().map(Option::unwrap_or_default);
            let catalog = crate::io::create_workspace_catalog_snapshot(std::path::Path::new(path), name, files("files")?, files("offline")?)?;
            serde_json::to_value(catalog).map_err(|error| crate::EngineError::Io(error.to_string()))
        }),
        cmd!(query "workspace.catalog_open", "Open Media Catalog", [], None, "{path} — read a saved media reference collection", always, |_, p| {
            let id = "workspace.catalog_open";
            let path = str_param(p, "path").filter(|path| !path.is_empty()).ok_or_else(|| bad(id, "`path` required"))?;
            let catalog = crate::io::open_workspace_catalog(std::path::Path::new(path))?;
            serde_json::to_value(catalog).map_err(|error| crate::EngineError::Io(error.to_string()))
        }),
        cmd!(noundo "workspace.catalog_collect", "Collect Catalog Media", [], None, "{path, output} — save a catalog and its media in a new collection folder beside the chosen destination", always, |_, p| {
            let id = "workspace.catalog_collect";
            let path = str_param(p, "path").filter(|path| !path.is_empty()).ok_or_else(|| bad(id, "`path` required"))?;
            let output = str_param(p, "output").filter(|path| !path.is_empty()).ok_or_else(|| bad(id, "`output` required"))?;
            let catalog = crate::io::collect_workspace_catalog(std::path::Path::new(path), std::path::Path::new(output))?;
            serde_json::to_value(catalog).map_err(|error| crate::EngineError::Io(error.to_string()))
        }),
        cmd!(query "workspace.find_production_channels", "Find Production Channels", [], None, "{roots: [folders], scene, take} — inspect recording metadata without importing media", always, |_, p| {
            let id = "workspace.find_production_channels";
            let roots: std::collections::BTreeSet<std::path::PathBuf> = p.get("roots")
                .and_then(|value| serde_json::from_value(value.clone()).ok())
                .ok_or_else(|| bad(id, "`roots` must be a list of folders"))?;
            let scene = str_param(p, "scene").ok_or_else(|| bad(id, "`scene` required"))?;
            let take = str_param(p, "take").ok_or_else(|| bad(id, "`take` required"))?;
            let report = crate::io::search_workspace_production_channels(&roots, scene, take, || false)?;
            serde_json::to_value(report).map_err(|error| crate::EngineError::Io(error.to_string()))
        }),
        cmd!(query "workspace.catalog_search_tags", "Find Catalog Assets by Tags", [], None, "{path, include?: comma-separated tags, exclude?: comma-separated tags}", always, |_, p| {
            let id = "workspace.catalog_search_tags";
            let arg = |key| p.get(key).map(|value| value.as_str().ok_or_else(|| bad(id, format!("`{key}` must be text")))).transpose().map(Option::unwrap_or_default);
            let path = str_param(p, "path").filter(|path| !path.is_empty()).ok_or_else(|| bad(id, "`path` required"))?;
            let query = crate::io::CatalogTagQuery::parse(arg("include")?, arg("exclude")?)?;
            let mut catalog = crate::io::open_workspace_catalog(std::path::Path::new(path))?;
            catalog.assets.retain(|asset| query.matches(asset));
            serde_json::to_value(catalog).map_err(|error| crate::EngineError::Io(error.to_string()))
        }),
        cmd!(query "workspace.recorded_channel_names", "Inspect Recorded Channel Names", [], None, "{path} — inspect named iXML channels", always, |_, p| {
            let id = "workspace.recorded_channel_names";
            let path = str_param(p, "path").ok_or_else(|| bad(id, "`path` is required"))?;
            let info = crate::io::recorded_channel_names(std::path::Path::new(path))?;
            serde_json::to_value(info).map_err(|why| crate::EngineError::Io(why.to_string()))
        }),
        cmd!(noundo "workspace.rename_recorded_channel", "Save Recorded Channel Name", [], None,
            "{path, channel, expected_name, name, expected_revision?} — atomically update the iXML track name",
            always, |_, p| {
                let id = "workspace.rename_recorded_channel";
                let path = str_param(p, "path").ok_or_else(|| bad(id, "`path` is required"))?;
                let channel = p["channel"].as_u64().and_then(|index| u16::try_from(index).ok()).filter(|index| *index > 0)
                    .ok_or_else(|| bad(id, "`channel` must be a one-based channel index"))?;
                let old = str_param(p, "expected_name").ok_or_else(|| bad(id, "`expected_name` must be text"))?;
                let name = str_param(p, "name").ok_or_else(|| bad(id, "`name` must be text"))?;
                let revision = p.get("expected_revision").map(|value| serde_json::from_value(value.clone())
                    .map_err(|_| bad(id, "`expected_revision` must be a file revision"))).transpose()?;
                crate::io::rename_recorded_channel(std::path::Path::new(path), channel, old, name, revision.as_ref())?;
                Ok(json!({"channel": channel, "name": name.trim()}))
            }
        ),
        cmd!(query "workspace.file_comment", "Read Embedded File Comment", [], None, "{path} — read the current Broadcast Wave description, if present", always, |_, p| {
            let id = "workspace.file_comment";
            let path = str_param(p, "path").filter(|path| !path.is_empty()).ok_or_else(|| bad(id, "`path` required"))?;
            let comment = crate::io::read_workspace_file_comment(std::path::Path::new(path))?;
            Ok(json!(comment))
        }),
        cmd!(query "workspace.file_comment_edit_info", "Inspect Editable File Comment", [], None, "{path} — read the description and revision of an editable Broadcast Wave file", always, |_, p| {
            let id = "workspace.file_comment_edit_info";
            let path = str_param(p, "path").filter(|path| !path.is_empty()).ok_or_else(|| bad(id, "`path` required"))?;
            let info = crate::io::workspace_file_comment_edit(std::path::Path::new(path))?;
            serde_json::to_value(info).map_err(|error| crate::EngineError::Io(error.to_string()))
        }),
        cmd!(noundo "workspace.set_file_comment", "Save Embedded File Comment", [], None, "{path, comment, expected_revision?} — replace an existing Broadcast Wave description", always, |_, p| {
            let id = "workspace.set_file_comment";
            let path = str_param(p, "path").filter(|path| !path.is_empty()).ok_or_else(|| bad(id, "`path` required"))?;
            let comment = str_param(p, "comment").ok_or_else(|| bad(id, "`comment` must be text"))?;
            let expected = p.get("expected_revision").map(|value| serde_json::from_value(value.clone())
                .map_err(|_| bad(id, "`expected_revision` must be a file revision"))).transpose()?;
            crate::io::edit_workspace_file_comment(std::path::Path::new(path), comment, expected.as_ref())?;
            Ok(json!({"comment": comment}))
        }),
        cmd!(noundo "workspace.catalog_edit", "Edit Media Catalog", [], None, "{path, edit: {operation: add|remove|add_folder|move_asset|move_folder|comment|comments|tags|relink, files?, asset?, assets?, name?, folder?, parent?, comment?, tags?, file?}}", always, |_, p| {
            let id = "workspace.catalog_edit";
            let path = str_param(p, "path").filter(|path| !path.is_empty()).ok_or_else(|| bad(id, "`path` required"))?;
            let edit = p.get("edit").ok_or_else(|| bad(id, "`edit` required"))?;
            let edit = serde_json::from_value(edit.clone()).map_err(|error| bad(id, error.to_string()))?;
            let catalog = crate::io::edit_workspace_catalog(std::path::Path::new(path), edit)?;
            serde_json::to_value(catalog).map_err(|error| crate::EngineError::Io(error.to_string()))
        }),
        cmd!(noundo "workspace.create_folder", "Create Workspace Folder", [], None, "{parent, name} — create a named subfolder in the chosen location", always, |_, p| {
            let id = "workspace.create_folder";
            let parent = str_param(p, "parent").filter(|value| !value.is_empty()).ok_or_else(|| bad(id, "`parent` required"))?;
            let name = str_param(p, "name").ok_or_else(|| bad(id, "`name` required"))?;
            let folder = crate::io::create_workspace_folder(std::path::Path::new(parent), name)?;
            Ok(json!({"path": folder}))
        }),
        cmd!(noundo "workspace.duplicate_files", "Duplicate Workspace Files", [], None, "{paths: [file]} — make uniquely named copies beside the originals", always, |_, p| {
            let paths: Vec<std::path::PathBuf> = p.get("paths").and_then(|value| serde_json::from_value(value.clone()).ok())
                .ok_or_else(|| bad("workspace.duplicate_files", "select files to duplicate"))?;
            let copies = crate::io::duplicate_workspace_files(&paths)?;
            Ok(json!({"paths": copies}))
        }),
        cmd!(noundo "workspace.copy_media_file", "Copy Media File", [], None, "{path, folder} — copy a file into a chosen folder without replacing an existing file", always, |_, p| {
            let id = "workspace.copy_media_file";
            let path = str_param(p, "path").filter(|path| !path.is_empty()).ok_or_else(|| bad(id, "`path` required"))?;
            let folder = str_param(p, "folder").filter(|folder| !folder.is_empty()).ok_or_else(|| bad(id, "`folder` required"))?;
            let copied = crate::io::copy_media_file(std::path::Path::new(path), std::path::Path::new(folder), |_| true)?;
            Ok(json!({"path": copied}))
        }),
        cmd!(noundo "workspace.transfer_file", "Transfer Workspace File", [], None, "{path, folder, copy?: bool, keep_both?: bool} — move within a volume or copy across volumes", always, |_, p| {
            let id = "workspace.transfer_file";
            let path_param = |key| str_param(p, key).filter(|value| !value.is_empty()).map(std::path::Path::new)
                .ok_or_else(|| bad(id, format!("`{key}` required")));
            let boolean = |key| p.get(key).map(|value| value.as_bool().ok_or_else(|| bad(id, format!("`{key}` must be true or false"))))
                .transpose().map(|value| value.unwrap_or(false));
            let outcome = crate::io::transfer_workspace_file(path_param("path")?, path_param("folder")?, boolean("copy")?, boolean("keep_both")?)?;
            serde_json::to_value(outcome).map_err(|error| crate::EngineError::Io(error.to_string()))
        }),
        cmd!(query "workspace.inspect_audio", "Inspect Workspace Audio", [], None, "{path, analyze_tempo?: bool} — bounded waveform preview, source duration and optional tempo in BPM", always, |_, p| {
            let id = "workspace.inspect_audio";
            let path = str_param(p, "path").filter(|path| !path.is_empty()).ok_or_else(|| bad(id, "`path` required"))?;
            let analyze_tempo = p.get("analyze_tempo").map(|value| value.as_bool().ok_or_else(|| bad(id, "`analyze_tempo` must be true or false"))).transpose()?.unwrap_or(false);
            let Some(inspection) = crate::io::inspect_workspace_audio(std::path::Path::new(path), analyze_tempo, || false)? else {
                return Ok(Value::Null);
            };
            let mut output = serde_json::to_value(&inspection).map_err(|error| crate::EngineError::Io(error.to_string()))?;
            output["duration_seconds"] = json!(inspection.duration_seconds());
            output["duration_beats"] = json!(inspection.duration_beats());
            Ok(output)
        }),
        cmd!(noundo "workspace.refresh_index", "Refresh Workspace Metadata Index", [], None, "{root, index_dir, force?: bool} — recursively refresh audio headers in a writable local index", always, |_, p| {
            let id = "workspace.refresh_index";
            let root = str_param(p, "root").filter(|root| !root.is_empty()).ok_or_else(|| bad(id, "`root` required"))?;
            let cache = str_param(p, "index_dir").filter(|path| !path.is_empty()).ok_or_else(|| bad(id, "`index_dir` required"))?;
            let force = p.get("force").map(|value| value.as_bool().ok_or_else(|| bad(id, "`force` must be true or false"))).transpose()?.unwrap_or(false);
            let report = crate::io::refresh_workspace_index(std::path::Path::new(root), std::path::Path::new(cache), force, || false)?;
            serde_json::to_value(report).map_err(|error| crate::EngineError::Io(error.to_string()))
        }),
        cmd!(query "workspace.search", "Search Workspace", [], None, "{root?, roots?, query?, by?: filename|preset_tag|catalog|library, text_match?: phrase|any|all, audio?: {channels?, sample_rate?}, metadata?: [{field, op, value}], index_dir?} — all media filters must match", always, |_, p| {
            let root = || str_param(p, "root").filter(|root| !root.is_empty()).map(std::path::Path::new)
                .ok_or_else(|| bad("workspace.search", "`root` required for folder searches"));
            let query = p.get("query").map(|value| value.as_str().ok_or_else(|| bad("workspace.search", "`query` must be text"))).transpose()?.unwrap_or("");
            let audio: crate::io::WorkspaceAudioFilter = p
                .get("audio")
                .map(|audio| serde_json::from_value(audio.clone()).map_err(|error| bad("workspace.search", format!("invalid audio filter ({error})"))))
                .transpose()?
                .unwrap_or_default();
            let mode = p.get("text_match").map(|value| serde_json::from_value(value.clone())
                .map_err(|_| bad("workspace.search", "`text_match` must be phrase, any or all"))).transpose()?.unwrap_or_default();
            let metadata: Vec<crate::io::WorkspaceMetadataCriterion> = p.get("metadata").map(|value| serde_json::from_value(value.clone())
                .map_err(|error| bad("workspace.search", format!("invalid metadata filter ({error})")))).transpose()?.unwrap_or_default();
            let cache = p.get("index_dir").map(|value| value.as_str().filter(|path| !path.is_empty()).map(std::path::Path::new)
                .ok_or_else(|| bad("workspace.search", "`index_dir` must be a folder path"))).transpose()?;
            let filters = crate::io::WorkspaceSearchFilters { mode, audio, metadata: &metadata };
            let matches = match p.get("by").map(Value::as_str) {
                None | Some(Some("filename")) => crate::io::search_workspace_media(root()?, query, filters, cache, || false),
                Some(Some("catalog")) => {
                    let cache = cache.ok_or_else(|| bad("workspace.search", "`index_dir` required for catalog searches"))?;
                    crate::io::search_workspace_catalog(cache, query, filters, || false)
                }
                Some(Some("library")) => {
                    let roots = p.get("roots").and_then(Value::as_array).filter(|roots| roots.len() <= 128)
                        .ok_or_else(|| bad("workspace.search", "`roots` must be a list of up to 128 folder paths"))?;
                    let roots = roots.iter().map(|root| root.as_str().filter(|root| !root.is_empty())
                        .ok_or_else(|| bad("workspace.search", "`roots` entries must be folder paths"))
                        .and_then(|root| std::path::absolute(root).map_err(|error| crate::EngineError::Io(error.to_string()))))
                        .collect::<Result<std::collections::BTreeSet<_>, _>>()?;
                    crate::io::search_workspace_library(&roots, query, filters, || false)
                }
                Some(Some("preset_tag")) if !audio.active() && metadata.is_empty() && cache.is_none() && p.get("text_match").is_none() => crate::io::search_track_presets(root()?, query, || false),
                Some(Some("preset_tag")) => return Err(bad("workspace.search", "term, audio and metadata filters apply to media searches")),
                _ => return Err(bad("workspace.search", "`by` must be filename, preset_tag, catalog or library")),
            }?;
            serde_json::to_value(matches).map_err(|error| crate::EngineError::Io(error.to_string()))
        }),
        cmd!(query "session.format_time", "Format Time", [], None, "{at: samples, format?: bars_beats|min_secs|timecode|feet_frames|samples}", always, |e, p| {
            let at = position_param(e, "session.format_time", p, "at")?.unwrap_or(0);
            let s = e.session();
            let f = str_param(p, "format").and_then(soundcraft_time::TimeFormat::from_id).unwrap_or(s.edit.main_counter);
            Ok(json!({"text": s.format_timeline_position(at, f)}))
        }),
    ]
}
