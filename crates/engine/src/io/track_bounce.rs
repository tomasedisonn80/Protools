//! A private output bus taps one track in a read-only bounce snapshot.

use super::{Arc, Bounce, ChannelFormat, Engine, EngineError, Path, PathBuf, Range, Result, Session, TrackId, TrackKind, same_path, stored_path};
use craft_audio::EncodeOptions;
use soundcraft_model::{AutoParam, Mixer, Route};

pub(crate) fn job(
    e: &Engine,
    id: TrackId,
    path: &Path,
    range: Range,
    encoding: &EncodeOptions,
    replace: bool,
    include_mix_controls: bool,
) -> Result<Bounce> {
    let s = e.session();
    let bad = |message: String| EngineError::BadParams("track.bounce".into(), message);
    let t = s
        .track(id)
        .filter(|track| track.kind.is_audio_path() && track.kind != TrackKind::Master)
        .ok_or_else(|| bad("Choose an audio, instrument or auxiliary track".into()))?;
    let source_layout = if t.kind == TrackKind::Instrument && t.channels() == 1 { ChannelFormat::Stereo } else { t.format };
    if source_layout.channels() > soundcraft_mix::MAX_CHANNELS {
        return Err(bad(format!("{} exceeds the track bounce channel limit", source_layout.label())));
    }
    let range = if range.is_empty() {
        let end = track_end(s, t);
        if end <= 0 {
            return Err(bad("Choose a non-empty range or a track with content".into()));
        }
        Range::new(0, end)
    } else {
        range
    };
    check_destination(e, path, replace)?;

    // The main mix's mono destination folds its centered stereo panner. Cancel that fixed
    // gain locally for a native-width file without changing the routing law of any feeder.
    let center_pan_compensation =
        if source_layout == ChannelFormat::Mono { -soundcraft_model::stereo_pan_depth(&s.edit).unwrap_or(-3.0) as f32 } else { 0.0 };
    let mut snapshot = s.clone();
    // A mono source needs two output channels to represent movement through its pan control.
    let layout = if include_mix_controls && source_layout == ChannelFormat::Mono { ChannelFormat::Stereo } else { source_layout };
    let bus = snapshot.add_bus("Track Bounce", layout);
    if let Some(t) = snapshot.track_mut(id) {
        t.inactive = false;
        t.mixer.record_arm = false;
        t.mixer.input_monitor = false;
        t.mixer.output = Route::Bus(bus);
        t.mixer.sends.fill(None);
        t.mixer.solo_safe = true;
        if !include_mix_controls {
            t.mixer.volume_db = center_pan_compensation;
            t.mixer.mute = false;
            t.mixer.vca = None;
            t.mixer.pan = Mixer::new(source_layout).pan;
            t.mixer.surround = None;
            t.automation.retain(|lane| matches!(lane.param, AutoParam::Plugin { slot, .. } if usize::from(slot) < soundcraft_model::INSERT_SLOTS));
        }
    }
    snapshot.edit.set_flag(&soundcraft_model::inactive_output_flag(id), false);
    Bounce::new(Arc::new(snapshot), path, range, encoding, Some(bus), false, false)
}

fn track_end(s: &Session, track: &soundcraft_model::Track) -> i64 {
    if let Some(cache) = soundcraft_model::freeze::cache(s, track)
        && let Some(audio) = s.pool.get(cache.source)
    {
        return audio.frames() as i64;
    }
    if matches!(track.kind, TrackKind::Aux | TrackKind::Folder) { s.content_end() } else { track.playlist().map_or(0, |playlist| playlist.end()) }
}

fn check_destination(e: &Engine, path: &Path, replace: bool) -> Result<()> {
    crate::file_access::check_write(path).map_err(EngineError::Io)?;
    let name = path.file_name().ok_or_else(|| EngineError::BadParams("track.bounce".into(), "Choose a bounce file name".into()))?;
    if cfg!(target_arch = "wasm32") {
        return Ok(());
    }
    let work = path.with_file_name(format!("{}.part", name.to_string_lossy()));
    if super::write_entry_exists(&work)? {
        return Err(EngineError::Io(format!("{}: a bounce work file already exists", work.display())));
    }
    let document = e.path.as_deref().map(Path::new);
    let session = e.session();
    let project_file = document.is_some_and(|project| same_path(project, path));
    let paths = session
        .sources
        .iter()
        .filter(|source| !source.path.is_empty())
        .map(|source| source.path.as_str())
        .chain(session.videos.iter().filter(|video| !video.path.is_empty()).map(|video| video.path.as_str()));
    let source_file = paths.into_iter().any(|stored| {
        let resolved = document.and_then(|doc| stored_path(stored, doc).ok()).or_else(|| session.folder.as_ref().map(|folder| folder.join(stored)));
        same_path(Path::new(stored), path) || resolved.is_some_and(|resolved: PathBuf| same_path(&resolved, path))
    });
    if project_file || source_file {
        return Err(EngineError::Io(format!("{}: choose a destination outside the current session's source files", path.display())));
    }
    if !replace && super::write_entry_exists(path)? {
        return Err(EngineError::Io(format!("{}: the file already exists; confirm replacement or choose another path", path.display())));
    }
    Ok(())
}
