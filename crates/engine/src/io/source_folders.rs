use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

use soundcraft_model::{Session, SourceId};

use super::{MediaWrites, Result, sanitize_name, stored_path, sync_dir};

/// Preserve existing folders below the session's managed media root. For linked files outside
/// that root, keep the paths below their shared parent, with no host absolute path in the copy.
pub(super) fn plan(session: &Session) -> BTreeMap<SourceId, PathBuf> {
    let base = session.folder.as_deref().filter(|path| !path.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let base = std::path::absolute(base).unwrap_or_else(|_| base.to_owned());
    let document = base.join("session.scraft");
    let managed = base.join("Audio Files");
    let parents: BTreeMap<_, _> = session
        .sources
        .iter()
        .filter_map(|src| {
            let path = stored_path(&src.path, &document).ok()?;
            Some((src.id, path.parent()?.to_owned()))
        })
        .collect();
    let external: Vec<_> = parents.values().filter(|path| !path.starts_with(&managed)).map(PathBuf::as_path).collect();
    let common = common_parent(&external);
    let mut assigned = BTreeMap::<PathBuf, PathBuf>::new();
    let mut used = BTreeSet::<(PathBuf, String)>::new();
    parents
        .into_iter()
        .map(|(id, parent)| {
            let anchor = if parent.starts_with(&managed) { Some(managed.as_path()) } else { common.as_deref().or_else(|| parent.parent()) };
            let mut relative = PathBuf::new();
            if let Some((anchor, suffix)) = anchor.and_then(|base| parent.strip_prefix(base).ok().map(|suffix| (base, suffix))) {
                let mut input = anchor.to_owned();
                for part in suffix.components() {
                    let Component::Normal(component) = part else { continue };
                    input.push(component);
                    if let Some(path) = assigned.get(&input) {
                        relative.clone_from(path);
                        continue;
                    }
                    let name = portable_component(&component.to_string_lossy());
                    for n in 0usize.. {
                        let candidate = if n == 0 { name.clone() } else { format!("{name}_{n:02}") };
                        let key = (relative.clone(), candidate.to_lowercase());
                        if used.insert(key) {
                            relative.push(candidate);
                            break;
                        }
                    }
                    assigned.insert(input.clone(), relative.clone());
                }
            }
            (id, relative)
        })
        .collect()
}

fn common_parent(external: &[&Path]) -> Option<PathBuf> {
    let first = *external.first()?;
    let common = first.ancestors().find(|path| external.iter().all(|file| file.starts_with(path)))?;
    // Unrelated volumes get their immediate named source folders. A shared named folder is
    // also retained when one or more source files live directly in it.
    if common.file_name().is_none() {
        None
    } else if external.contains(&common) {
        common.parent().map(Path::to_owned)
    } else {
        Some(common.to_owned())
    }
}

pub(super) fn portable_component(name: &str) -> String {
    let name: String = sanitize_name(name).chars().take(50).collect();
    let name = name.trim_end_matches(['.', ' ']);
    if crate::file_access::is_device_name(name) { format!("_{name}") } else { name.to_owned() }
}

pub(super) fn audio_path(folder: &Path, name: &str) -> String {
    Path::new("Audio Files").join(folder).join(name).to_string_lossy().replace('\\', "/")
}

/// Claim and track each component separately. Existing media folders may be shared, but a
/// symlink cannot redirect a copy out of its chosen destination tree.
pub(super) fn make_subfolder(audio_dir: &Path, folder: &Path, media: &mut MediaWrites) -> Result<PathBuf> {
    let mut dir = audio_dir.to_owned();
    for component in folder.components() {
        let Component::Normal(name) = component else { continue };
        let next = dir.join(name);
        media.mkdir(&next, false)?;
        sync_dir(&dir);
        dir = next;
    }
    Ok(dir)
}
