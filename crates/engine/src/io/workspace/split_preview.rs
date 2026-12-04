use super::decode_workspace_preview;
use crate::Result;
use crate::io::{canonical_path, probe_audio_file};
use craft_audio::{AudioBuffer, AudioInfo, CodecId};
use soundcraft_model::FileFormat;
use std::path::{Path, PathBuf};

/// Whether the filename names one channel of a possible PCM split-stereo pair.
pub fn can_preview_split_stereo(path: &Path) -> bool {
    split_name(path).is_some()
}

fn split_name(path: &Path) -> Option<(&str, &str, &str)> {
    let ext = path.extension()?.to_str()?;
    if !["wav", "wave", "aif", "aiff", "aifc"].iter().any(|format| ext.eq_ignore_ascii_case(format)) {
        return None;
    }
    let (name, suffix) = path.file_stem()?.to_str()?.rsplit_once('.')?;
    (!name.is_empty() && matches!(suffix, "L" | "l" | "R" | "r")).then_some((name, suffix, ext))
}

fn companion(path: &Path) -> Option<(PathBuf, PathBuf, bool)> {
    let (name, suffix, ext) = split_name(path)?;
    let missing = match suffix {
        "L" => ['R', 'r'],
        "l" => ['r', 'R'],
        "R" => ['L', 'l'],
        _ => ['l', 'L'],
    };
    let folder = canonical_path(path.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or(Path::new("."))).ok()?;
    let chosen = canonical_path(path).ok()?;
    if chosen.parent() != Some(&folder) {
        return None;
    }
    let other = missing.into_iter().find_map(|channel| {
        let sibling = canonical_path(folder.join(format!("{name}.{channel}.{ext}"))).ok()?;
        (sibling.parent() == Some(&folder) && sibling != chosen).then_some(sibling)
    })?;
    Some((chosen, other, suffix.eq_ignore_ascii_case("l")))
}

fn mono_pcm(path: &Path) -> Option<AudioInfo> {
    let (info, known) = probe_audio_file(path).ok()?;
    let format = FileFormat::of(&info);
    (known && info.frames > 0 && info.channels == 1 && info.codec == CodecId::Pcm && matches!(format, FileFormat::Wav | FileFormat::Aiff))
        .then_some(info)
}

/// Read a compatible companion from the same folder, using the normal bounded audition decoder.
/// If the companion is absent, incompatible, unreadable, or outside the read scope, audition the selection alone.
pub fn decode_workspace_split_preview(path: &Path, canceled: impl Fn() -> bool) -> Result<Option<AudioBuffer>> {
    let Some(selected) = decode_workspace_preview(path, &canceled)? else { return Ok(None) };
    Ok(add_companion(path, selected, &canceled))
}

pub(super) fn add_companion(path: &Path, mut selected: AudioBuffer, canceled: &impl Fn() -> bool) -> Option<AudioBuffer> {
    if selected.channels.len() != 1 || canceled() {
        return (!canceled()).then_some(selected);
    }
    let pair = companion(path).and_then(|(chosen, other, left)| {
        let expected = mono_pcm(&chosen)?;
        let found = mono_pcm(&other)?;
        (expected.sample_rate == found.sample_rate && expected.frames == found.frames && FileFormat::of(&expected) == FileFormat::of(&found))
            .then_some((other, left))
    });
    if let Some((other, left)) = pair
        && let Ok(Some(mut other)) = decode_workspace_preview(&other, canceled)
        && other.channels.len() == 1
        && other.sample_rate == selected.sample_rate
        && other.frames() == selected.frames()
        && let Some(channel) = other.channels.pop()
    {
        selected.channels.push(channel);
        if !left {
            selected.channels.swap(0, 1);
        }
    }
    (!canceled()).then_some(selected)
}
