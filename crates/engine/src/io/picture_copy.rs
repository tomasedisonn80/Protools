use super::{EngineError, MediaWrites, Result, Session, copy_new, file_found, is_managed_file, make_dir, stored_path, sync_dir};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub(super) const PORTABLE_PICTURE: &str = "media.portable_picture";
const VIDEO_FOLDER: &str = "Video Files";

/// Write the pictures alongside the destination document. Paths stored in its JSON are relative;
/// the returned paths are absolute so an open document can play them immediately.
pub(super) fn copy_pictures(session: &mut Session, dir: &Path, include: bool, exclusive: bool, writes: &mut MediaWrites) -> Result<Vec<String>> {
    if !include || session.videos.is_empty() {
        return Ok(Vec::new());
    }
    make_dir(dir)?;
    let dir = if dir.as_os_str().is_empty() { Path::new(".") } else { dir };
    let dir = std::path::absolute(dir).map_err(|err| EngineError::Io(format!("{}: {err}", dir.display())))?;
    let video_dir = dir.join(VIDEO_FOLDER);
    let source_doc = session.folder.as_deref().unwrap_or(Path::new(".")).join("session.scraft");
    let mut written = HashMap::<PathBuf, PathBuf>::new();
    let mut links = Vec::with_capacity(session.videos.len());
    let mut created = false;
    for video in &mut session.videos {
        let source = stored_path(&video.path, &source_doc).map_err(|why| EngineError::Io(format!("{}: {why}", video.path)))?;
        crate::file_access::check_read(&source).map_err(EngineError::Io)?;
        if !file_found(&source) {
            return Err(EngineError::Io(format!("{}: picture file is missing", source.display())));
        }
        let filename = if let Some(filename) = written.get(&source) {
            filename.clone()
        } else if is_managed_file(&source, &video_dir) {
            source.file_name().map(PathBuf::from).ok_or_else(|| EngineError::Io(format!("{}: picture file has no name", source.display())))?
        } else {
            if !created {
                writes.mkdir(&video_dir, exclusive)?;
                created = true;
            }
            let filename = copy_named_picture(&source, &video_dir, writes)?;
            written.insert(source, filename.clone());
            filename
        };
        let relative = Path::new(VIDEO_FOLDER).join(filename);
        // Use the same path syntax that the native audio writer stores on every platform.
        video.path = relative.to_str().ok_or_else(|| EngineError::Io("The picture path must be valid Unicode".into()))?.replace('\\', "/");
        links.push(dir.join(relative).to_str().ok_or_else(|| EngineError::Io("The picture path must be valid Unicode".into()))?.to_owned());
    }
    if created {
        sync_dir(&video_dir);
    }
    session.edit.set_flag(PORTABLE_PICTURE, true);
    Ok(links)
}

fn copy_named_picture(source: &Path, dir: &Path, writes: &mut MediaWrites) -> Result<PathBuf> {
    let source_stem = source.file_stem().and_then(std::ffi::OsStr::to_str).unwrap_or("Picture");
    let stem: String = super::sanitize_name(source_stem).chars().take(50).collect();
    let extension =
        source.extension().and_then(std::ffi::OsStr::to_str).filter(|ext| ext.len() <= 10 && ext.bytes().all(|b| b.is_ascii_alphanumeric()));
    for suffix in 0..10_000 {
        let mut name = if suffix == 0 { stem.clone() } else { format!("{stem}_{suffix:02}") };
        if let Some(ext) = extension {
            name.push('.');
            name.push_str(ext);
        }
        let path = dir.join(&name);
        crate::file_access::check_write(&path).map_err(EngineError::Io)?;
        match copy_new(source, &path) {
            Ok(()) => {
                writes.files.push(path);
                return Ok(PathBuf::from(name));
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(err) => return Err(EngineError::Io(format!("{}: {err}", path.display()))),
        }
    }
    Err(EngineError::Io(format!("{}: no free file name for {stem}", dir.display())))
}
