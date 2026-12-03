//! Bounded filename searches of user-selected media libraries.

use super::{EngineError, Path, PathBuf, Result, WorkspaceEntry, workspace_children};
use serde::Serialize;

const MAX_MATCHES: usize = 1_000;
const MAX_ENTRIES: usize = 100_000;
const MAX_DEPTH: usize = 32;

#[derive(Debug, Serialize)]
pub struct WorkspaceMatches {
    pub paths: Vec<PathBuf>,
    pub skipped: usize,
    pub limited: bool,
}

/// Search media and session filenames beneath `root`, ignoring case and retaining at most 1,000 hits.
/// `None` means the caller canceled, so any partial results should be discarded.
pub fn search_workspace(root: &Path, query: &str, canceled: impl Fn() -> bool) -> Result<Option<WorkspaceMatches>> {
    if query.trim().is_empty() {
        return Err(EngineError::BadParams("workspace.search".into(), "enter a filename to search for".into()));
    }
    let root = std::path::absolute(root).map_err(|error| EngineError::Io(error.to_string()))?;
    walk(&root, &query.trim().to_lowercase(), canceled, workspace_children)
}

fn walk<I>(root: &Path, query: &str, canceled: impl Fn() -> bool, mut children: impl FnMut(&Path) -> Result<I>) -> Result<Option<WorkspaceMatches>>
where
    I: Iterator<Item = std::io::Result<WorkspaceEntry>>,
{
    let mut report = WorkspaceMatches { paths: Vec::new(), skipped: 0, limited: false };
    if canceled() {
        return Ok(None);
    }
    let mut stack = vec![children(root)?];
    let mut inspected = 0;
    while let Some(entries) = stack.last_mut() {
        if canceled() {
            return Ok(None);
        }
        let Some(entry) = entries.next() else {
            stack.pop();
            continue;
        };
        if inspected >= MAX_ENTRIES {
            report.limited = true;
            break;
        }
        inspected += 1;
        let Ok(entry) = entry else {
            report.skipped += 1;
            continue;
        };
        let name = entry.path.file_name().unwrap_or_default().to_string_lossy();
        if name.starts_with('.') {
            continue;
        }
        if entry.directory {
            if stack.len() >= MAX_DEPTH {
                report.limited = true;
            } else {
                match children(&entry.path) {
                    Ok(entries) => stack.push(entries),
                    Err(_) => report.skipped += 1,
                }
            }
        } else if entry.file && name.to_lowercase().contains(query) && is_workspace_media(&entry.path) {
            if crate::file_access::check_read(&entry.path).is_err() {
                report.skipped += 1;
                continue;
            }
            if report.paths.len() == MAX_MATCHES {
                report.limited = true;
                break;
            }
            report.paths.push(entry.path);
        }
    }
    if canceled() {
        return Ok(None);
    }
    report.paths.sort_by_cached_key(|path| path.to_string_lossy().to_lowercase());
    Ok(Some(report))
}

fn is_workspace_media(path: &Path) -> bool {
    let extension = path.extension().and_then(std::ffi::OsStr::to_str).unwrap_or_default().to_ascii_lowercase();
    craft_audio::DECODE_EXTENSIONS.contains(&extension.as_str()) || ["mid", "midi", soundcraft_model::SESSION_EXTENSION].contains(&extension.as_str())
}

#[cfg(test)]
mod tests {
    use super::{EngineError, MAX_MATCHES, Path, WorkspaceEntry, search_workspace, walk, workspace_children};
    use crate::file_access::{AutomationRoots, confine};

    #[test]
    fn workspace_filename_search_finds_nested_media_and_skips_an_unreadable_folder() {
        let root = crate::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Workspace-Search").unwrap();
        for folder in ["First", "Second/Deeper", "Unavailable", ".Hidden"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        let expected = [root.join("First/Harp.wav"), root.join("Second/Deeper/HARP.aiff")];
        for path in expected.iter().cloned().chain([
            root.join("First/Harp.txt"),
            root.join("Second/Violin.wav"),
            root.join("Unavailable/Harp.wav"),
            root.join(".Hidden/Harp.wav"),
        ]) {
            // The search reads names and types only; no audio decoder is involved.
            std::fs::write(path, []).unwrap();
        }
        let report = walk(
            &root,
            "harp",
            || false,
            |path| {
                if path.ends_with("Unavailable") { Err(EngineError::Io("permission denied".into())) } else { workspace_children(path) }
            },
        )
        .unwrap()
        .unwrap();
        assert_eq!(report.paths, expected);
        assert_eq!(report.skipped, 1);
        assert!(!report.limited);
        let roots = AutomationRoots::new(&[&root.join("First")], &[]).unwrap().unwrap();
        assert!(confine(Some(&roots), || search_workspace(&root, "harp", || false)).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn workspace_filename_search_is_bounded_and_cancellation_discards_partial_results() {
        let root = Path::new(".");
        let children = |_: &Path| {
            Ok((0..MAX_MATCHES + 2).map(move |i| Ok(WorkspaceEntry { path: root.join(format!("Tone {i}.wav")), directory: false, file: true })))
        };
        let report = walk(root, "tone", || false, children).unwrap().unwrap();
        assert_eq!(report.paths.len(), MAX_MATCHES);
        assert!(report.limited);
        let checks = std::cell::Cell::new(0);
        let canceled = || {
            let count = checks.get();
            checks.set(count + 1);
            count > 3
        };
        assert!(walk(root, "tone", canceled, children).unwrap().is_none());
    }
}
