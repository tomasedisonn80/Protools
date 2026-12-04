//! Inspect production tags on disk without decoding audio or importing it.

use super::{EntryMatch, MAX_METADATA_PROBES, walk_roots_with_policy, wave_chunks, workspace_children};
use crate::io::{
    field_recorder::{MAX_IXML_BYTES, parse_ixml},
    open_checked_file,
};
use crate::{EngineError, Result, file_access};
use craft_audio::{ByteSource, ReadSeekSource};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

#[derive(Serialize)]
pub struct WorkspaceProductionCandidate {
    pub path: PathBuf,
    pub channels: u16,
    pub names: BTreeMap<u16, String>,
}

#[derive(Serialize)]
pub struct WorkspaceProductionMatches {
    pub candidates: Vec<WorkspaceProductionCandidate>,
    pub skipped: usize,
    pub limited: bool,
}

pub fn search_workspace_production_channels(
    roots: &BTreeSet<PathBuf>,
    scene: &str,
    take: &str,
    canceled: impl Fn() -> bool,
) -> Result<Option<WorkspaceProductionMatches>> {
    let scene = scene.trim().to_lowercase();
    let take = take.trim().to_lowercase();
    if roots.is_empty()
        || roots.len() > 128
        || roots.iter().any(|path| path.as_os_str().is_empty())
        || scene.is_empty()
        || take.is_empty()
        || scene.len() > 256
        || take.len() > 256
    {
        return Err(EngineError::BadParams(
            "workspace.find_production_channels".into(),
            "Choose one to 128 source folders and enter a scene and take of up to 256 bytes each.".into(),
        ));
    }
    let roots = roots
        .iter()
        .map(|root| {
            file_access::check_read(root).map_err(EngineError::Io)?;
            std::path::absolute(root).map_err(|error| EngineError::Io(error.to_string()))
        })
        .collect::<Result<BTreeSet<_>>>()?;
    let mut probes = 0;
    let mut candidates = BTreeMap::new();
    let report = walk_roots_with_policy(roots.iter().map(PathBuf::as_path), &canceled, workspace_children, true, |path| {
        let wave = super::extension(path);
        if !matches!(wave.as_str(), "wav" | "wave" | "rf64") || candidates.contains_key(path) {
            return Ok(EntryMatch::Excluded);
        }
        if probes == MAX_METADATA_PROBES {
            return Ok(EntryMatch::Limit);
        }
        probes += 1;
        if let Some(candidate) = inspect(path, &scene, &take, &canceled)? {
            candidates.insert(path.to_owned(), candidate);
            return Ok(EntryMatch::Confirmed);
        }
        Ok(EntryMatch::Excluded)
    })?;
    Ok(report.map(|report| WorkspaceProductionMatches {
        candidates: report.paths.iter().filter_map(|path| candidates.remove(path)).collect(),
        skipped: report.skipped,
        limited: report.limited,
    }))
}

fn inspect(path: &Path, scene: &str, take: &str, canceled: &impl Fn() -> bool) -> Result<Option<WorkspaceProductionCandidate>> {
    let io_error = |error: std::io::Error| EngineError::Io(format!("{}: {error}", path.display()));
    let (file, path) = open_checked_file(path)?;
    let file = ReadSeekSource::new(file).map_err(io_error)?;
    let Some([(xml_at, size), (format, format_size), (_, data_size)]) = wave_chunks(&file, [b"iXML", b"fmt ", b"data"], canceled) else {
        return Ok(None);
    };
    if size == 0 || size > MAX_IXML_BYTES as u64 || format_size < 16 || data_size == 0 {
        return Ok(None);
    }
    let mut bytes = [0; 2];
    file.read_at(format + 2, &mut bytes).map_err(io_error)?;
    let channels = u16::from_le_bytes(bytes);
    if channels == 0 || canceled() {
        return Ok(None);
    }
    let mut xml = vec![0; size as usize];
    file.read_at(xml_at, &mut xml).map_err(io_error)?;
    let matching = parse_ixml(&xml, channels).filter(|tags| {
        tags.scene.as_ref().is_some_and(|value| value.to_lowercase() == scene) && tags.take.as_ref().is_some_and(|value| value.to_lowercase() == take)
    });
    Ok(matching.map(|tags| WorkspaceProductionCandidate { path, channels, names: tags.channels }))
}
