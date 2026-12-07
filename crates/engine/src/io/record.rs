use super::import::{MAX_IMPORT_SAMPLES, add_source};
#[cfg(test)]
use super::session::{save_copy, save_session};
use super::{AudioBuffer, Clip, Engine, EngineError, FileFormat, OsStr, Path, PathBuf, Range, Samples, Session, TrackId, read_file};

/// Samples the round trip through the audio interface adds to a recorded take. A positive delay
/// is removed from the take's source offset so the captured material lands on its played position.
pub const INPUT_DELAY_KEY: &str = "record.input_delay_samples";

/// The configured interface round-trip delay in samples.
pub fn input_delay(session: &Session) -> Samples {
    session.edit.value(INPUT_DELAY_KEY, 0.0).clamp(0.0, 10_000_000.0) as Samples
}

/// A recording's plan, made when it starts: each record-enabled track's take file, where the
/// takes start on the timeline, the loop length they split into when loop recording, and the
/// punch range they're trimmed to.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Recording {
    pub start: Samples,
    pub pass: Option<Samples>,
    pub punch: Option<Range>,
    /// The input's sample rate, which the take files are written at.
    pub rate: u32,
    pub takes: Vec<Take>,
    /// Separate punched regions recorded from one continuous take. Empty for an ordinary pass.
    #[serde(default)]
    pub regions: Vec<Range>,
}

/// One track's take file.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Take {
    pub track: TrackId,
    pub path: PathBuf,
    pub channels: usize,
    #[serde(default)]
    pub split_mono: bool,
}

impl Take {
    pub fn paths(&self, part: usize) -> Vec<PathBuf> {
        let first = if self.split_mono && (2..=16).contains(&self.channels) {
            (0..self.channels).map(|channel| soundcraft_model::recording::split_channel_path(&self.path, channel, self.channels)).collect()
        } else {
            vec![self.path.clone()]
        };
        if part == 1 { first } else { first.iter().map(|path| take_part(path, part)).collect() }
    }
}

/// The `part`-th file (2, 3, …) of a take whose first file is `first`: a take recorded into
/// `Vox_01.wav` goes on in `Vox_01-2.wav`, `Vox_01-3.wav` and so on once a file holds
/// [`take_file_samples`]. The name keeps the first file's extension and adds `-part` to its
/// stem (an absent extension defaults to WAV); `part` is taken as given, the recorder
/// asks for 2 and up.
pub fn take_part(first: &Path, part: usize) -> PathBuf {
    let mut name = first.file_stem().unwrap_or_default().to_os_string();
    name.push(format!("-{part}."));
    name.push(first.extension().unwrap_or(std::ffi::OsStr::new("wav")));
    first.with_file_name(name)
}

/// The most samples (frames × channels) one take file recorded at `rate` holds in a session at
/// `session_rate`, so that each file can be placed and the saved session opened again: no more
/// than an import ([`MAX_IMPORT_SAMPLES`]), and, when the take is converted to the session's rate,
/// no more than a conversion keeps per channel. The recorder goes on in the take's next file
/// ([`take_part`]) before one holds more. A `session_rate` of 0 gives the import limit.
pub fn take_file_samples(rate: u32, session_rate: u32) -> u64 {
    let import = MAX_IMPORT_SAMPLES as u64;
    if rate == session_rate {
        return import;
    }
    let converted = import.min(soundcraft_dsp::offline::MAX_OFFLINE_SAMPLES as u64);
    converted.saturating_mul(u64::from(rate)).checked_div(u64::from(session_rate)).map_or(import, |n| n.min(import))
}

/// Place recorded take files as `plan` says, as one undo step ("Record").
pub fn place_recording(e: &mut Engine, plan: &Recording, takes: Vec<(TrackId, PathBuf)>) -> Vec<soundcraft_model::ClipId> {
    place_recording_with_motion(e, plan, takes, &[])
}

pub fn place_recording_with_motion(
    e: &mut Engine,
    plan: &Recording,
    takes: Vec<(TrackId, PathBuf)>,
    motion: &[soundcraft_model::renderer_inputs::PositionUpdate],
) -> Vec<soundcraft_model::ClipId> {
    place_recording_with_return_alignment(e, plan, takes, motion, &[])
}

pub fn place_recording_with_return_alignment(
    e: &mut Engine,
    plan: &Recording,
    takes: Vec<(TrackId, PathBuf)>,
    motion: &[soundcraft_model::renderer_inputs::PositionUpdate],
    alignment: &[(TrackId, Samples)],
) -> Vec<soundcraft_model::ClipId> {
    let motion = if plan.punch.is_some() { motion } else { &[] };
    if !plan.takes.iter().any(|take| take.split_mono) {
        return add_recording_in(e, plan.start, takes, plan.pass, plan.punch, &plan.regions, motion, alignment);
    }
    let mut tracks = Vec::new();
    for take in &plan.takes {
        let available: std::collections::HashSet<_> =
            takes.iter().filter(|(track, _)| *track == take.track).map(|(_, path)| path.as_path()).collect();
        let mut groups = Vec::new();
        for part in 1..=available.len() {
            let paths = take.paths(part);
            let present = paths.iter().filter(|path| available.contains(path.as_path())).count();
            if present != paths.len() {
                if present > 0 {
                    e.message(format!("{}: a split take channel is missing; the incomplete part was left on disk", take.path.display()));
                }
                break;
            }
            groups.push(paths);
        }
        tracks.push((take.track, groups));
    }
    place_recording_tracks(e, plan.start, tracks, plan.pass, plan.punch, &plan.regions, motion, alignment)
}

/// Turn recorded take files into clips at `start`, as one undo step ("Record"); each file is the
/// source of its clips. `takes` are grouped by track; a track's files, in the order given (the
/// recorder's order: first file, then [`take_part`] 2, 3, …), are one take that went on in a new
/// file when one was full, and its clips are cut where one file ends and the next begins. A file
/// that can't be read ends its take there: where the files after it go depends on its length. With
/// `pass` (loop recording), a take becomes one clip per pass (at most 1000), each pass after the
/// first on a new playlist.
pub fn add_recording(e: &mut Engine, start: Samples, takes: Vec<(TrackId, PathBuf)>, pass: Option<Samples>) -> Vec<soundcraft_model::ClipId> {
    add_recording_in(e, start, takes, pass, None, &[], &[], &[])
}

/// [`add_recording`] limited to the `punch` range: each clip is cut to it before it's placed, so
/// the material around the punch isn't overwritten.
fn add_recording_in(
    e: &mut Engine,
    start: Samples,
    takes: Vec<(TrackId, PathBuf)>,
    pass: Option<Samples>,
    punch: Option<Range>,
    regions: &[Range],
    motion: &[soundcraft_model::renderer_inputs::PositionUpdate],
    alignment: &[(TrackId, Samples)],
) -> Vec<soundcraft_model::ClipId> {
    let mut tracks: Vec<(TrackId, Vec<Vec<PathBuf>>)> = Vec::new();
    for (tid, path) in takes {
        match tracks.iter_mut().find(|(t, _)| *t == tid) {
            Some((_, files)) => files.push(vec![path]),
            None => tracks.push((tid, vec![vec![path]])),
        }
    }
    place_recording_tracks(e, start, tracks, pass, punch, regions, motion, alignment)
}

fn place_recording_tracks(
    e: &mut Engine,
    start: Samples,
    tracks: Vec<(TrackId, Vec<Vec<PathBuf>>)>,
    pass: Option<Samples>,
    punch: Option<Range>,
    regions: &[Range],
    motion: &[soundcraft_model::renderer_inputs::PositionUpdate],
    alignment: &[(TrackId, Samples)],
) -> Vec<soundcraft_model::ClipId> {
    let before = e.session_arc();
    let hz = e.session().sample_rate.hz();
    let configured_input_delay = input_delay(e.session());
    // Without a loop or a punch every file is placed whole, so each is decoded once, here. With
    // one, each file's length is parsed from its header first (the file is read, not decoded); a
    // file is decoded once the take is laid out and it holds a kept span, one file at a time, so
    // a punch on a take of several files decodes no more than the files it keeps.
    let every_file_placed = pass.is_none() && punch.is_none();
    let mut out = Vec::new();
    for (tid, paths) in tracks {
        let mut files = Vec::new();
        for paths in paths {
            let read = match paths.as_slice() {
                [path] if every_file_placed => read_take_file(path, hz),
                [path] => measure_take_file(path, hz),
                _ => load_split_take(paths, hz, every_file_placed),
            };
            // Where the files after an unreadable one go depends on its length: the take ends there.
            let Ok(file) = read.inspect_err(|err| e.message(err.to_string())) else { break };
            if file.shortened {
                e.message(format!("{}: split channels differ in length; only complete frames were placed", file.path.display()));
            }
            files.push(file);
        }
        if files.is_empty() {
            continue;
        }
        let delay = configured_input_delay.saturating_add(alignment.iter().find(|(track, _)| *track == tid).map_or(0, |&(_, delay)| delay.max(0)));
        let (clips, problems) = place_take(e.session_mut(), tid, files, start, pass, punch, delay, regions);
        for problem in problems {
            e.message(problem);
        }
        out.extend(clips);
    }
    if !out.is_empty() {
        super::recorded_motion::apply(e.session_mut(), &out, motion);
        e.push_undo("Record", before);
    }
    out
}

/// Replace a clip's source samples with a recorded take, writing the source file in place. The
/// samples outside the clip keep their old values. Returns the number of frames replaced.
pub fn destructive_overwrite(e: &mut Engine, clip: soundcraft_model::ClipId, take: &Path) -> Result<usize, EngineError> {
    let (_, target) = e.session().find_clip(clip).ok_or_else(|| EngineError::Io("choose an audio clip to overwrite".into()))?;
    let soundcraft_model::ClipContent::Audio { source: source_id, offset } = target.content else {
        return Err(EngineError::Io("destructive overwrite needs an audio clip".into()));
    };
    let source = e
        .session()
        .sources
        .iter()
        .find(|source| source.id == source_id)
        .cloned()
        .ok_or_else(|| EngineError::Io("the clip's source is missing".into()))?;
    let audio = e.session().pool.get(source_id).cloned().ok_or_else(|| EngineError::Io("the clip's audio is unavailable".into()))?;
    let hz = e.session().sample_rate.hz();
    let (take_audio, _, _) = decode_take(take, hz)?;
    let start = usize::try_from(offset.max(0)).unwrap_or(usize::MAX);
    let count = (target.length.max(0) as usize).min(take_audio.frames()).min(audio.buffer.frames().saturating_sub(start));
    if count == 0 {
        return Err(EngineError::Io("the take or clip has no samples to overwrite".into()));
    }
    let mut buffer = audio.buffer.clone();
    for (channel, destination) in buffer.channels.iter_mut().enumerate() {
        let Some(replacement) = take_audio.channels.get(channel.min(take_audio.channels.len().saturating_sub(1))) else { continue };
        let end = start.saturating_add(count).min(destination.len());
        for (slot, value) in destination[start..end].iter_mut().zip(replacement.iter()) {
            *slot = *value;
        }
    }
    let root = e.path.as_deref().and_then(|path| Path::new(path).parent()).map(Path::to_path_buf);
    let path = Path::new(&source.path);
    let path = if path.is_absolute() { path.to_path_buf() } else { root.unwrap_or_default().join(path) };
    let encoding = match source.format {
        FileFormat::Wav => craft_audio::EncodeFormat::Wav,
        FileFormat::Aiff => craft_audio::EncodeFormat::Aiff,
        _ => return Err(EngineError::Io("destructive overwrite supports WAV and AIFF sources".into())),
    };
    let options = craft_audio::EncodeOptions::new(encoding).with_bit_depth(craft_audio::BitDepth::Float32);
    let bytes = craft_audio::encode(&buffer, &options).map_err(|error| EngineError::Io(error.to_string()))?;
    super::write_file(&path.to_string_lossy(), &bytes)?;
    if let Some(row) = e.session_mut().sources.iter_mut().find(|row| row.id == source_id) {
        row.frames = buffer.frames() as u64;
    }
    e.session_mut().pool.insert(source_id, std::sync::Arc::new(soundcraft_model::SourceAudio::new(buffer)));
    Ok(count)
}

/// One file of a take: its length at the session's rate (`hz`), whether it is recorded at
/// another rate, and its audio at the session's rate once read.
struct TakeFile {
    path: PathBuf,
    split: Vec<PathBuf>,
    shortened: bool,
    len: Samples,
    resampled: bool,
    format: FileFormat,
    audio: Option<AudioBuffer>,
}

/// A take file's audio at the session's rate `hz`, and whether it was recorded at another rate.
fn decode_take(path: &Path, hz: u32) -> Result<(AudioBuffer, bool, FileFormat), EngineError> {
    let bytes = read_file(path)?;
    let (info, mut buf) = craft_audio::decode(&bytes, None).map_err(|err| EngineError::Io(format!("{}: {err}", path.display())))?;
    let resampled = buf.sample_rate != hz && buf.sample_rate > 0;
    if resampled {
        buf.channels = soundcraft_dsp::offline::resample(&buf.channels, buf.sample_rate, hz);
        buf.sample_rate = hz;
    }
    Ok((buf, resampled, FileFormat::of(&info)))
}

/// A take file read and decoded, at the session's rate `hz`.
fn read_take_file(path: &Path, hz: u32) -> Result<TakeFile, EngineError> {
    let (buf, resampled, format) = decode_take(path, hz)?;
    let len = i64::try_from(buf.frames()).unwrap_or(0);
    Ok(TakeFile { path: path.to_path_buf(), split: Vec::new(), shortened: false, len, resampled, format, audio: Some(buf) })
}

/// A take file's length at the session's rate `hz`, parsed from its header, without decoding it.
fn measure_take_file(path: &Path, hz: u32) -> Result<TakeFile, EngineError> {
    let bytes = read_file(path)?;
    let info = craft_audio::probe(&bytes, None).map_err(|err| EngineError::Io(format!("{}: {err}", path.display())))?;
    let resampled = info.sample_rate != hz && info.sample_rate > 0;
    let frames = usize::try_from(info.frames).unwrap_or(usize::MAX);
    let len = if resampled { soundcraft_dsp::offline::resampled_len(frames, info.sample_rate, hz) } else { frames };
    Ok(TakeFile {
        path: path.to_path_buf(),
        split: Vec::new(),
        shortened: false,
        len: i64::try_from(len).unwrap_or(i64::MAX),
        resampled,
        format: FileFormat::of(&info),
        audio: None,
    })
}

fn load_split_take(paths: Vec<PathBuf>, rate: u32, decode: bool) -> Result<TakeFile, EngineError> {
    let first = paths.first().ok_or_else(|| EngineError::Io("a split take has no channel files".into()))?;
    let format = match soundcraft_model::recording::RecordingFormat::from_path(first) {
        soundcraft_model::recording::RecordingFormat::Wav => FileFormat::Wav,
        soundcraft_model::recording::RecordingFormat::Aiff => FileFormat::Aiff,
    };
    let (len, shortened, audio) = if decode {
        let (audio, shortened) = super::split_source::load(&paths, rate)?;
        (audio.frames() as i64, shortened, Some(audio))
    } else {
        let lengths = paths.iter().map(|path| measure_take_file(path, rate).map(|file| file.len)).collect::<Result<Vec<_>, _>>()?;
        let len = lengths.iter().copied().min().unwrap_or_default();
        (len, lengths.iter().any(|length| *length != len), None)
    };
    Ok(TakeFile { path: first.clone(), split: paths, shortened, len, resampled: false, format, audio })
}

/// Place one track's take, from its files in order, as [`add_recording_in`] says. A file that
/// holds a kept span and isn't decoded yet is decoded now; one that can't be ends the take there,
/// as an unreadable file does, and what went wrong is returned beside the clips.
fn place_take(
    s: &mut Session,
    tid: TrackId,
    files: Vec<TakeFile>,
    start: Samples,
    pass: Option<Samples>,
    punch: Option<Range>,
    return_delay: Samples,
    regions: &[Range],
) -> (Vec<soundcraft_model::ClipId>, Vec<String>) {
    let mut problems = Vec::new();
    let Some(track) = s.track(tid) else {
        return (Vec::new(), problems);
    };
    let color_start = track.active_playlist;
    let hz = s.sample_rate.hz();
    // The span of the take each file holds.
    let mut len: i64 = 0;
    let files: Vec<_> = files
        .into_iter()
        .map(|f| {
            let from = len;
            len = len.saturating_add(f.len);
            (f, Range::new(from, len))
        })
        .collect();
    let color_passes = pass.is_some_and(|length| length > 0) && s.edit.flag("options.color_loop_takes");
    let pass = pass.unwrap_or(len).max(1);
    // Work out what each pass keeps first, so a file nothing is placed from isn't read or registered.
    let mut kept_passes = Vec::new();
    if !regions.is_empty() {
        let take = Range::new(start, start.saturating_add(len));
        for region in regions {
            let Some(kept) = region.intersect(&take) else { continue };
            let offset = kept.start.saturating_sub(start).saturating_add(return_delay);
            let source_start = offset.max(0);
            kept_passes.push((source_start, Range::new(source_start, source_start.saturating_add(kept.len())), kept.start));
        }
    }
    for offset in (0..len).step_by(usize::try_from(pass).unwrap_or(usize::MAX)).take(1_000).filter(|_| regions.is_empty()) {
        let n = pass.min(len - offset);
        if offset > 0 && n < pass / 8 {
            break;
        }
        let (clip_start, cut, clip_len) = match punch {
            Some(p) => {
                let Some(kept) = Range::new(start, start.saturating_add(n)).intersect(&p) else { continue };
                (kept.start, kept.start.saturating_sub(start), kept.len())
            }
            None => (start, 0, n),
        };
        // What this pass keeps, as a span of the take, and where that span starts on the timeline.
        let source_start = offset.saturating_add(cut).saturating_add(return_delay);
        kept_passes.push((offset, Range::new(source_start, source_start.saturating_add(clip_len)), clip_start));
    }
    let mut sources = Vec::new();
    for (file, span) in files {
        if !kept_passes.iter().any(|(_, kept, _)| kept.intersect(&span).is_some()) {
            continue;
        }
        let read = match file.audio {
            Some(buf) => Ok(buf),
            None if !file.split.is_empty() => super::split_source::load(&file.split, hz).map(|(audio, _)| audio),
            None => decode_take(&file.path, hz).map(|(buf, _, _)| buf),
        };
        let buf = match read {
            Ok(buf) => buf,
            Err(err) => {
                problems.push(err.to_string());
                break;
            }
        };
        // (its clips stay within what it holds, should the header have said more)
        let span = Range::new(span.start, span.start.saturating_add(i64::try_from(buf.frames()).unwrap_or(0).min(span.len())));
        let stem = file.path.file_stem().and_then(OsStr::to_str).unwrap_or("Take");
        let name = if file.split.is_empty() { stem } else { stem.rsplit_once('.').map_or(stem, |(name, _)| name) }.to_string();
        let src = add_source(s, &name, buf, Some(&file.path.to_string_lossy()), file.format);
        if !file.split.is_empty() {
            let paths: Vec<_> = file.split.iter().map(|path| path.to_string_lossy().into_owned()).collect();
            if let Err(error) = super::split_source::set_paths(s, src, &paths) {
                problems.push(error.to_string());
                break;
            }
        }
        if let Some(x) = s.sources.last_mut() {
            x.unsaved = file.resampled;
        }
        sources.push((src, name, span));
    }
    let last_offset = kept_passes.iter().map(|(offset, _, _)| *offset).max().unwrap_or(0);
    let single_playlist = !regions.is_empty() || s.edit.flag("options.loop_takes_single_playlist");
    let mute_earlier = regions.is_empty();
    let punch_fade = s.edit.value("edit.punch_crossfade_samples", 0.0).max(0.0) as Samples;
    let mut out = Vec::new();
    for (offset, kept, clip_start) in kept_passes {
        if offset > 0 && !single_playlist {
            append_recording_playlist(s, tid);
        }
        let color = color_passes.then(|| {
            let palette = &soundcraft_model::TRACK_COLORS;
            let pass_index = (offset / pass) as usize;
            // Skip neighboring hues in the 16-color palette so adjacent takes are easy to tell apart.
            palette[(color_start + pass_index * 7) % palette.len()]
        });
        for (src, name, span) in &sources {
            let Some(piece) = kept.intersect(span) else { continue };
            let cid = s.new_clip_id();
            let at = clip_start.saturating_add(piece.start - kept.start);
            let mut clip = Clip::audio(cid, name.as_str(), *src, piece.start - span.start, at, piece.len());
            clip.color = color;
            if let Some(p) = punch {
                let len = punch_fade.min(clip.length / 2);
                if at == p.start {
                    clip.fade_in.len = len;
                }
                if at.saturating_add(clip.length) == p.end {
                    clip.fade_out.len = len;
                }
            }
            let earlier = mute_earlier && single_playlist && offset < last_offset;
            if single_playlist && offset > 0 {
                if let Some(pl) = s.track_mut(tid).and_then(|t| t.playlist_mut()) {
                    pl.clips.push(clip);
                    pl.sort();
                }
                if earlier && let Some(c) = s.find_clip_mut(cid) {
                    c.muted = true;
                }
            } else {
                crate::edit::place_recorded_clip(s, tid, clip);
                if earlier && let Some(c) = s.find_clip_mut(cid) {
                    c.muted = true;
                }
            }
            out.push(cid);
        }
    }
    (out, problems)
}

pub(super) fn append_recording_playlist(s: &mut Session, tid: TrackId) {
    if let Some(t) = s.track_mut(tid) {
        t.playlists.push(soundcraft_model::Playlist::new(format!("{}.{:02}", t.name, t.playlists.len() + 1)));
        t.active_playlist = t.playlists.len() - 1;
    }
}

/// Where a take recording from `start` shows while it holds `len` samples, as it will be placed:
/// just the pass under way when loop recording in passes of `pass`, within the `punch` range.
/// Returns the timeline position of its first sample and the span it covers.
pub fn live_span(start: Samples, pass: Option<Samples>, punch: Option<Range>, len: Samples) -> Option<(Samples, Range)> {
    let origin = start.saturating_sub(pass.filter(|p| *p > 0).map_or(0, |p| len / p * p));
    let span = Range::new(start, origin.saturating_add(len));
    Some((origin, span.intersect(&punch.unwrap_or(span))?))
}

#[cfg(test)]
mod record_tests {
    use super::super::plan_takes;
    use super::*;
    use serde_json::json;
    use soundcraft_model::SourceId;

    fn armed(e: &mut Engine, name: &str, format: &str, input: &str) -> TrackId {
        let id = e.execute("track.new", &json!({"name": name, "format": format})).unwrap()["tracks"][0].as_u64().unwrap();
        e.execute("track.input", &json!({"tracks": [id], "input": input})).unwrap();
        e.execute("mix.record_arm", &json!({"tracks": [id], "value": true})).unwrap();
        TrackId(id)
    }

    fn write_take(path: &Path, frames: usize) {
        let mut bytes = craft_audio::wav_float_header(48_000, 1, frames as u64).unwrap();
        bytes.extend((0..frames).flat_map(|i| (i as f32 / frames as f32 - 0.5).to_le_bytes()));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    fn write_stereo_take(path: &Path, frames: usize, left: f32, right: f32) {
        let mut bytes = craft_audio::wav_float_header(48_000, 2, frames as u64).unwrap();
        bytes.extend((0..frames).flat_map(|_| left.to_le_bytes().into_iter().chain(right.to_le_bytes())));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    fn write_impulse_take(path: &Path, frames: usize, impulses: &[usize]) {
        let mut bytes = craft_audio::wav_float_header(48_000, 1, frames as u64).unwrap();
        bytes.extend((0..frames).flat_map(|i| if impulses.contains(&i) { 0.75f32 } else { 0.0 }.to_le_bytes()));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    #[test]
    fn armed_tracks_get_new_take_files_used_in_place() {
        let dir = std::env::temp_dir().join(format!("soundcraft-takes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut e = Engine::default();
        let vox = armed(&mut e, "Vox", "mono", "In 2");
        let gtr = armed(&mut e, "Gtr", "stereo", "In 3-4");
        write_take(&dir.join("Audio Files/Vox_01.wav"), 10);
        let plan = plan_takes(&e, &dir, 4).unwrap();
        assert_eq!(plan, vec![(vox, vec![1], dir.join("Audio Files/Vox_02.wav")), (gtr, vec![2, 3], dir.join("Audio Files/Gtr_01.wav"))]);
        assert_eq!(plan_takes(&e, &dir, 2).unwrap()[1].1, vec![0, 1]);

        let session = dir.join("Song.scraft").to_string_lossy().into_owned();
        e.execute("session.save_as", &json!({"path": session})).unwrap();
        write_take(&plan[0].2, 4_800);
        let clips = add_recording(&mut e, 96_000, vec![(vox, plan[0].2.clone())], None);
        let clip = e.session().find_clip(clips[0]).unwrap().1.clone();
        assert_eq!((clip.start, clip.length), (96_000, 4_800));
        assert_eq!(save_session(&mut e, &session).unwrap(), 0);
        let src = e.session().sources.last().unwrap().clone();
        assert_eq!((src.name.as_str(), src.path.as_str(), src.unsaved, src.frames), ("Vox_02", "Audio Files/Vox_02.wav", false, 4_800));
        e.execute("edit.undo", &json!({})).unwrap();
        assert!(e.session().find_clip(clips[0]).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn named_input_parent_and_mono_subpaths_choose_their_device_channels() {
        let dir = std::env::temp_dir().join(format!("soundcraft-named-inputs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut e = Engine::default();
        e.execute("setup.io_inputs", &json!({"action":"create","name":"In 5-6","format":"stereo","first_channel":4})).unwrap();
        let left = armed(&mut e, "Left", "mono", "In 5-6 L");
        let right = armed(&mut e, "Right", "mono", "In 5-6 R");
        let pair = armed(&mut e, "Pair", "stereo", "In 5-6");
        let plan = plan_takes(&e, &dir, 8).unwrap();
        let inputs = |track| plan.iter().find(|(id, _, _)| *id == track).unwrap().1.clone();
        assert_eq!(inputs(left), [4], "the left subpath starts at the explicit device channel");
        assert_eq!(inputs(right), [5], "the right subpath is the next device channel");
        assert_eq!(inputs(pair), [4, 5], "the parent captures the named stereo pair");

        armed(&mut e, "Wide", "stereo", "In 5-6 L");
        let error = plan_takes(&e, &dir, 8).unwrap_err().to_string();
        assert!(error.contains("is 1 channel(s) wide"), "a track wider than its named path is refused: {error}");

        let mut narrow = Engine::default();
        narrow.execute("setup.io_inputs", &json!({"action":"create","name":"In 5-6","format":"stereo","first_channel":4})).unwrap();
        armed(&mut narrow, "Pair", "stereo", "In 5-6");
        let error = plan_takes(&narrow, &dir, 5).unwrap_err().to_string();
        assert!(error.contains("needs device channels 5-6"), "a path beyond the device is refused: {error}");
        let error = plan_takes(&narrow, &dir, 0).unwrap_err().to_string();
        assert!(error.contains("no audio inputs are available"), "a zero-width device cannot plan a named capture: {error}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn explicit_named_input_channels_keep_stereo_order_after_save_and_reopen() {
        let dir = std::env::temp_dir().join(format!("soundcraft-named-order-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut e = Engine::default();
        e.execute("setup.io_inputs", &json!({"action":"create","name":"In 5-6","format":"stereo","first_channel":4})).unwrap();
        let pair = armed(&mut e, "Pair", "stereo", "In 5-6");
        let plan = plan_takes(&e, &dir, 8).unwrap();
        assert_eq!(plan[0].1, [4, 5], "the named path maps its logical channels to hardware 5 and 6");
        write_stereo_take(&plan[0].2, 64, 0.2, 0.7);
        let clips = add_recording(&mut e, 2_000, vec![(pair, plan[0].2.clone())], None);
        let document = dir.join("Ordered.scraft");
        save_session(&mut e, document.to_str().unwrap()).unwrap();
        let mut reopened = Engine::default();
        assert!(super::super::open_session(&mut reopened, &document).unwrap().is_empty());
        let (_, clip) = reopened.session().find_clip(clips[0]).unwrap();
        assert_eq!((clip.start, clip.length), (2_000, 64));
        let source = clip.source().unwrap();
        let channels = &reopened.session().pool.get(source).unwrap().buffer.channels;
        assert!((channels[0][8] - 0.2).abs() < 1e-6 && (channels[1][8] - 0.7).abs() < 1e-6, "the captured left and right channels keep their order");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn stereo_parent_and_generated_mono_subpaths_capture_the_matching_persisted_take() {
        let dir = std::env::temp_dir().join(format!("soundcraft-stereo-parent-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut e = Engine::default();
        e.execute("setup.io_inputs", &json!({"action":"create","name":"In 5-6","format":"stereo","first_channel":4})).unwrap();
        let left = armed(&mut e, "Left", "mono", "In 5-6 L");
        let right = armed(&mut e, "Right", "mono", "In 5-6 R");
        let pair = armed(&mut e, "Pair", "stereo", "In 5-6");
        let plan = plan_takes(&e, &dir, 8).unwrap();
        let inputs = |track| plan.iter().find(|(id, _, _)| *id == track).unwrap().1.clone();
        assert_eq!(inputs(left), [4]);
        assert_eq!(inputs(right), [5]);
        assert_eq!(inputs(pair), [4, 5]);
        write_stereo_take(plan.iter().find(|(id, _, _)| *id == pair).unwrap().2.as_path(), 48, -0.4, 0.4);
        let pair_path = plan.iter().find(|(id, _, _)| *id == pair).unwrap().2.clone();
        let clips = add_recording(&mut e, 1_500, vec![(pair, pair_path)], None);
        let document = dir.join("Parent.scraft");
        save_session(&mut e, document.to_str().unwrap()).unwrap();
        let mut reopened = Engine::default();
        assert!(super::super::open_session(&mut reopened, &document).unwrap().is_empty());
        let (_, clip) = reopened.session().find_clip(clips[0]).unwrap();
        let channels = &reopened.session().pool.get(clip.source().unwrap()).unwrap().buffer.channels;
        assert!((channels[0][4] + 0.4).abs() < 1e-6 && (channels[1][4] - 0.4).abs() < 1e-6, "the stereo parent take keeps both channel files");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn tracks_capture_to_allocated_folders_and_reopen_with_their_takes_and_settings() {
        let root = crate::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Allocation").unwrap();
        let root = crate::file_access::plain(std::fs::canonicalize(root).unwrap());
        let first = root.join("Voice Captures");
        let second = root.join("Room Captures");
        for folder in [&first, &second] {
            std::fs::create_dir(folder).unwrap();
        }
        let document = root.join("Allocation.scraft");
        let mut engine = Engine::default();
        let vox = armed(&mut engine, "Vox", "mono", "In 1");
        let room = armed(&mut engine, "Room", "mono", "In 2");
        let set = |engine: &mut Engine, params: serde_json::Value| engine.execute("setup.disk_allocation", &params).unwrap();
        set(&mut engine, json!({"path": &first}));
        set(&mut engine, json!({"track": room.0, "path": "Room Captures"}));
        save_session(&mut engine, document.to_str().unwrap()).unwrap();
        let plan = plan_takes(&engine, &root, 2).unwrap();
        assert_eq!(plan[0], (vox, vec![0], first.join("Vox_01.wav")));
        assert_eq!(plan[1], (room, vec![1], second.join("Room_01.wav")));
        write_take(&plan[0].2, 240);
        write_take(&plan[1].2, 480);
        let takes = plan.iter().map(|(id, _, path)| (*id, path.clone())).collect();
        let clips = add_recording(&mut engine, 100, takes, None);
        assert_eq!(clips.len(), 2);
        save_session(&mut engine, document.to_str().unwrap()).unwrap();

        let mut reopened = Engine::default();
        assert!(super::super::open_session(&mut reopened, &document).unwrap().is_empty());
        let allocation = set(&mut reopened, json!({}));
        assert_eq!(allocation["root"], first.to_str().unwrap());
        assert_eq!(allocation["tracks"][1]["custom"], "Room Captures");
        for ((track, _, capture), (clip, frames)) in plan.iter().zip(clips.into_iter().zip([240, 480])) {
            assert!(capture.is_file());
            let (placed_track, placed) = reopened.session().find_clip(clip).unwrap();
            assert_eq!(placed_track, *track);
            assert_eq!((placed.start, placed.length), (100, frames));
            assert!(reopened.session().pool.get(placed.source().unwrap()).is_some());
        }
        set(&mut engine, json!({"track": room.0, "path": null}));
        assert_eq!(plan_takes(&engine, &root, 2).unwrap()[1].2.parent(), Some(first.as_path()));
        set(&mut engine, json!({"track": room.0, "path": "Offline"}));
        assert!(plan_takes(&engine, &root, 2).unwrap_err().to_string().contains("Offline"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn sessions_reopen_wav_and_aiff_takes_after_moving_them_from_the_capture_folder() {
        use craft_audio::{BitDepth, Container, EncodeFormat, EncodeOptions};
        use soundcraft_model::recording::RecordingFormat;
        let dir = std::env::temp_dir().join(format!("soundcraft-take-containers-reopen-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let input = AudioBuffer { sample_rate: 44_100, channels: vec![(0..4096).map(|sample| (sample as f32 / 100.0).sin() * 0.25).collect()] };
        for (format, codec, container, stored_format) in [
            (RecordingFormat::Wav, EncodeFormat::Wav, Container::Wav, FileFormat::Wav),
            (RecordingFormat::Aiff, EncodeFormat::Aiff, Container::Aiff, FileFormat::Aiff),
        ] {
            let mut engine = Engine::default();
            engine.execute("session.new", &json!({"name": "Take", "recording_format": format.label()})).unwrap();
            let track = armed(&mut engine, "Keys", "mono", "In 1");
            let cache = dir.join(format!("capture-{}", format.extension()));
            let plan = plan_takes(&engine, &cache, 1).unwrap();
            let path = &plan[0].2;
            assert_eq!(path.extension().unwrap(), format.extension());
            assert_eq!(take_part(path, 2).extension(), path.extension());
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let bytes = craft_audio::encode(&input, &EncodeOptions::new(codec).with_bit_depth(BitDepth::Float32)).unwrap();
            std::fs::write(path, &bytes).unwrap();
            let clips = add_recording(&mut engine, 12_000, vec![(track, path.clone())], None);
            let clip = engine.session().find_clip(clips[0]).unwrap().1.clone();
            let original = engine.session().pool.get(engine.session().sources[0].id).unwrap().buffer.channels.clone();
            let session = dir.join(format.extension()).join("Take.scraft");
            engine.execute("session.save_as", &json!({"path": session})).unwrap();
            std::fs::remove_dir_all(cache).unwrap();

            assert!(super::super::open_session(&mut engine, &session).unwrap().is_empty());
            assert_eq!(RecordingFormat::of(engine.session()), format);
            assert_eq!(engine.session().find_clip(clips[0]).unwrap().1, &clip);
            let source = &engine.session().sources[0];
            let saved_path = session.parent().unwrap().join(&source.path);
            let info = craft_audio::probe(&std::fs::read(saved_path).unwrap(), None).unwrap();
            assert_eq!((source.format, info.container, info.sample_rate), (stored_format, container, 48_000));
            assert_eq!(engine.session().pool.get(source.id).unwrap().buffer.channels, original);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn split_and_interleaved_takes_reopen_with_one_clip_and_matching_channel_routing() {
        use craft_audio::{BitDepth, EncodeFormat, EncodeOptions};
        let dir = std::env::temp_dir().join(format!("soundcraft-linked-take-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let input = [vec![0.25, 0.5, 0.75], vec![-0.125, -0.375, -0.625]];
        for split in [false, true] {
            let mut engine = Engine::default();
            engine.execute("session.new", &json!({"name": "Take", "split_mono": split})).unwrap();
            let track = armed(&mut engine, "Stereo", "stereo", "In 1-2");
            let capture = dir.join(format!("capture-{split}"));
            let (_, inputs, path) = plan_takes(&engine, &capture, 2).unwrap().remove(0);
            let take = Take { track, path, channels: inputs.len(), split_mono: split };
            let paths = take.paths(1);
            assert_eq!(paths.len(), if split { 2 } else { 1 });
            let opts = EncodeOptions::new(EncodeFormat::Wav).with_bit_depth(BitDepth::Float32);
            std::fs::create_dir_all(paths[0].parent().unwrap()).unwrap();
            for (i, path) in paths.iter().enumerate() {
                let channels = if split { vec![input[i].clone()] } else { input.to_vec() };
                let bytes = craft_audio::encode(&AudioBuffer { sample_rate: 48_000, channels }, &opts).unwrap();
                std::fs::write(path, bytes).unwrap();
            }
            let plan = Recording { start: 24_000, pass: None, punch: None, rate: 48_000, takes: vec![take], regions: Vec::new() };
            if split {
                assert!(place_recording(&mut engine, &plan, vec![(track, paths[0].clone())]).is_empty());
                assert!(engine.messages.last().unwrap().contains("a split take channel is missing"));
            }
            let clips = place_recording(&mut engine, &plan, paths.into_iter().map(|path| (track, path)).collect());
            assert_eq!(clips.len(), 1);
            let destination = dir.join(format!("saved-{split}")).join("Take.scraft");
            engine.execute("session.save_as", &json!({"path": destination})).unwrap();
            std::fs::remove_dir_all(capture).unwrap();
            assert!(super::super::open_session(&mut engine, &destination).unwrap().is_empty());
            let (track_id, clip) = engine.session().find_clip(clips[0]).unwrap();
            assert_eq!((track_id, clip.start, clip.length), (track, 24_000, 3));
            assert_eq!(engine.session().track(track_id).unwrap().mixer.output, soundcraft_model::Route::Main);
            let source = &engine.session().sources[0];
            assert_eq!(engine.session().pool.get(source.id).unwrap().buffer.channels, input);
            let paths = super::super::split_source::channel_paths(engine.session(), source).unwrap_or_else(|| vec![source.path.clone()]);
            assert_eq!(paths.len(), if split { 2 } else { 1 });
            for (channel, path) in paths.iter().enumerate() {
                let bytes = std::fs::read(destination.parent().unwrap().join(path)).unwrap();
                let (_, audio) = craft_audio::decode(&bytes, None).unwrap();
                assert_eq!(audio.channels, if split { vec![input[channel].clone()] } else { input.to_vec() });
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_loop_take_becomes_one_clip_per_pass_and_autosaves_in_place() {
        let dir = std::env::temp_dir().join(format!("soundcraft-loop-take-{}", std::process::id()));
        let path = dir.join("Audio Files/Vox_01.wav");
        write_take(&path, 1_050);
        let mut e = Engine::default();
        let vox = armed(&mut e, "Vox", "mono", "In 1");
        assert_eq!(add_recording(&mut e, 1_000, vec![(vox, path.clone())], Some(400)).len(), 3);
        assert_eq!(save_copy(&e, &dir.join("Untitled.scraft").to_string_lossy()).unwrap(), 0);
        let t = e.session().track(vox).unwrap();
        let passes: Vec<_> = t.playlists.iter().flat_map(|p| p.clips.iter().map(|c| (c.source_offset(), c.start, c.length))).collect();
        assert_eq!(passes, vec![(0, 1_000, 400), (400, 1_000, 400), (800, 1_000, 250)]);
        assert!(t.playlists.iter().flat_map(|playlist| &playlist.clips).all(|clip| clip.color.is_none()));
        assert_eq!((t.active_playlist, t.playlists[2].name.as_str()), (2, "Vox.03"));
        e.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(e.session().track(vox).unwrap().playlists.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_complete_clip_covered_by_a_pass_moves_to_an_alternate_playlist() {
        let dir = std::env::temp_dir().join(format!("soundcraft-record-preserve-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("Audio Files/Vox_01.wav");
        write_take(&path, 400);
        let mut e = Engine::default();
        let vox = armed(&mut e, "Vox", "mono", "In 1");
        let old = Clip::audio(e.session_mut().new_clip_id(), "Kept", SourceId(1), 0, 1_000, 400);
        e.session_mut().track_mut(vox).unwrap().playlist_mut().unwrap().clips.push(old.clone());
        e.execute("mix.overlap_to_playlist", &json!({"recording":true})).unwrap();
        add_recording(&mut e, 1_000, vec![(vox, path)], None);
        let track = e.session().track(vox).unwrap();
        assert_eq!(track.playlists.len(), 2);
        assert_eq!(track.playlists[1].clips, vec![old], "the covered take keeps its source, position and name");
        assert!(track.playlist().unwrap().clips.iter().any(|clip| clip.name == "Vox_01"), "the new take stays active");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn input_delay_compensation_puts_a_late_impulse_on_its_played_timeline_position() {
        let dir = std::env::temp_dir().join(format!("soundcraft-input-delay-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("Audio Files/Delayed.wav");
        write_impulse_take(&path, 1_000, &[240]);
        let place = |delay: i64| {
            let mut e = Engine::default();
            let track = armed(&mut e, "Input", "mono", "In 1");
            e.execute("setup.record_input_delay", &json!({"samples": delay})).unwrap();
            let take = Take { track, path: path.clone(), channels: 1, split_mono: false };
            let plan = Recording { start: 1_000, pass: None, punch: None, rate: 48_000, takes: vec![take], regions: Vec::new() };
            let clip = place_recording(&mut e, &plan, vec![(track, path.clone())])[0];
            let (_, clip) = e.session().find_clip(clip).unwrap();
            let soundcraft_model::ClipContent::Audio { source, offset } = clip.content else { panic!("audio") };
            let impulse = e.session().pool.get(source).unwrap().buffer.channels[0].iter().position(|sample| *sample > 0.5).unwrap();
            (clip.start, offset, e.session().sample_rate.hz(), impulse)
        };
        let (start, offset, _, impulse) = place(240);
        assert_eq!(offset, 240);
        assert_eq!(start + impulse as i64 - offset, 1_000, "the delayed impulse lands on its played position");
        let (start, offset, _, impulse) = place(0);
        assert_eq!(offset, 0);
        assert_eq!(start + impulse as i64 - offset, 1_240, "without compensation the interface delay remains");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_punch_take_keeps_pre_punch_material_for_an_earlier_extension() {
        let dir = std::env::temp_dir().join(format!("soundcraft-punch-handle-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("Audio Files/Punch.wav");
        write_impulse_take(&path, 1_200, &[120, 600]);
        let mut e = Engine::default();
        let track = armed(&mut e, "Input", "mono", "In 1");
        let take = Take { track, path: path.clone(), channels: 1, split_mono: false };
        let plan = Recording { start: 0, pass: None, punch: Some(Range::new(500, 700)), rate: 48_000, takes: vec![take], regions: Vec::new() };
        let clip = place_recording(&mut e, &plan, vec![(track, path)])[0];
        let before = e.session().find_clip(clip).unwrap().1.clone();
        let soundcraft_model::ClipContent::Audio { source, offset } = before.content else { panic!("audio") };
        assert_eq!((before.start, before.length, offset), (500, 200, 500));
        assert_eq!(e.session().pool.get(source).unwrap().buffer.channels[0][120], 0.75, "the pass kept the pre-punch event");
        e.execute("edit.trim_clip", &json!({"clip": clip, "start": 100})).unwrap();
        let (_, extended) = e.session().find_clip(clip).unwrap();
        let soundcraft_model::ClipContent::Audio { offset, .. } = extended.content else { panic!("audio") };
        assert_eq!((extended.start, offset), (100, 100));
        assert!(extended.range().contains(120), "the earlier handle now exposes the pre-punch event");
        assert_eq!(e.session().pool.get(source).unwrap().buffer.channels[0][120], 0.75, "extending uses existing audio, not silence");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn configured_punch_crossfades_fade_only_the_take_edges() {
        let dir = std::env::temp_dir().join(format!("soundcraft-punch-fade-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("Audio Files/Vox_01.wav");
        write_take(&path, 400);
        let mut e = Engine::default();
        let vox = armed(&mut e, "Vox", "mono", "In 1");
        assert_eq!(
            e.execute("setup.punch_crossfade", &json!({"length":{"seconds":0.25}})).unwrap()["length"],
            12_000,
            "the stored length accepts a seconds object"
        );
        e.execute("setup.punch_crossfade", &json!({"length":50})).unwrap();
        let take = Take { track: vox, path: path.clone(), channels: 1, split_mono: false };
        let plan =
            Recording { start: 1_000, pass: None, punch: Some(Range::new(1_200, 1_400)), rate: 48_000, takes: vec![take], regions: Vec::new() };
        let clips = place_recording(&mut e, &plan, vec![(vox, path)]);
        assert_eq!(clips.len(), 1);
        let clip = e.session().find_clip(clips[0]).unwrap().1;
        assert_eq!((clip.start, clip.length), (1_200, 200), "the fade does not move the take");
        assert_eq!((clip.fade_in.len, clip.fade_out.len), (50, 50), "both punch edges get the configured fade");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn destructive_overwrite_replaces_only_the_clip_samples_and_requires_confirmation() {
        use serde_json::json;

        let dir = std::env::temp_dir().join(format!("soundcraft-destructive-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let source_path = dir.join("Take.wav");
        let source = AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.1, 0.2, 0.3]] };
        std::fs::write(&source_path, craft_audio::encode(&source, &craft_audio::EncodeOptions::default()).unwrap()).unwrap();
        let take_path = dir.join("Punch.wav");
        let take = AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.9]] };
        std::fs::write(&take_path, craft_audio::encode(&take, &craft_audio::EncodeOptions::default()).unwrap()).unwrap();

        let mut e = Engine::default();
        let track = e.session_mut().add_track(soundcraft_model::TrackKind::Audio, soundcraft_model::ChannelFormat::Mono, Some("Take"));
        let src = add_source(e.session_mut(), "Take", source, Some(&source_path.to_string_lossy()), FileFormat::Wav);
        let clip = Clip::audio(e.session_mut().new_clip_id(), "Take", src, 1, 0, 1);
        let clip_id = clip.id;
        e.session_mut().track_mut(track).unwrap().playlist_mut().unwrap().clips.push(clip);
        let no_mode = e.execute("transport.destructive_overwrite", &json!({"clip":clip_id.0,"take":take_path,"confirm":true}));
        assert!(no_mode.is_err(), "destructive mode has to be explicit");
        e.execute("options.destructive_record", &json!({"value":true})).unwrap();
        let no_confirm = e.execute("transport.destructive_overwrite", &json!({"clip":clip_id.0,"take":take_path}));
        assert!(no_confirm.is_err(), "the consequence must be confirmed first");
        let untouched = craft_audio::decode(&std::fs::read(&source_path).unwrap(), None).unwrap().1.channels[0][1];
        assert!((untouched - 0.2).abs() < 1e-6, "a refused overwrite changes nothing: {untouched}");
        let report = e.execute("transport.destructive_overwrite", &json!({"clip":clip_id.0,"take":take_path,"confirm":true})).unwrap();
        assert_eq!(report["frames"], 1);
        let audio = craft_audio::decode(&std::fs::read(&source_path).unwrap(), None).unwrap().1.channels[0].clone();
        assert!((audio[0] - 0.1).abs() < 1e-6 && (audio[1] - 0.9).abs() < 1e-6 && (audio[2] - 0.3).abs() < 1e-6, "{audio:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn two_quick_punch_regions_share_one_continuous_source_with_their_handles() {
        let dir = std::env::temp_dir().join(format!("soundcraft-quickpunch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("Audio Files/Vox_01.wav");
        write_take(&path, 1_200);
        let mut e = Engine::default();
        let vox = armed(&mut e, "Vox", "mono", "In 1");
        let take = Take { track: vox, path: path.clone(), channels: 1, split_mono: false };
        let plan = Recording {
            start: 1_000,
            pass: None,
            punch: None,
            rate: 48_000,
            takes: vec![take],
            regions: vec![Range::new(1_000, 1_200), Range::new(1_500, 1_900)],
        };
        let clips = place_recording(&mut e, &plan, vec![(vox, path)]);
        assert_eq!(clips.len(), 2);
        let track = e.session().track(vox).unwrap();
        let placed = &track.playlists[0].clips;
        assert_eq!(placed.iter().map(|clip| clip.range()).collect::<Vec<_>>(), [Range::new(1_000, 1_200), Range::new(1_500, 1_900)]);
        let source = |clip: &soundcraft_model::Clip| match &clip.content {
            soundcraft_model::ClipContent::Audio { source, offset } => (*source, *offset),
            _ => panic!("audio"),
        };
        let (first_source, first_offset) = source(&placed[0]);
        let (second_source, second_offset) = source(&placed[1]);
        assert_eq!((first_source, first_offset), (second_source, second_offset.saturating_sub(500)));
        assert_eq!(e.session().pool.get(first_source).unwrap().frames(), 1_200, "both edits keep the one pass source and its handles");
        assert!(e.undo());
        assert!(e.session().track(vox).unwrap().clips().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn loop_passes_stay_on_one_playlist_with_earlier_passes_muted_when_asked() {
        use soundcraft_model::ClipContent;
        let dir = std::env::temp_dir().join(format!("soundcraft-loop-single-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("Audio Files/Vox_01.wav");
        write_take(&path, 1_050);
        let mut e = Engine::default();
        let vox = armed(&mut e, "Vox", "mono", "In 1");
        e.execute("mix.loop_takes_new_playlists", &json!({"value":false})).unwrap();
        assert_eq!(add_recording(&mut e, 1_000, vec![(vox, path.clone())], Some(400)).len(), 3);
        let track = e.session().track(vox).unwrap();
        assert_eq!((track.playlists.len(), track.active_playlist), (1, 0));
        let clips = &track.playlists[0].clips;
        assert_eq!(clips.len(), 3, "all three passes stay available on the active playlist");
        assert_eq!(clips.iter().map(|clip| (clip.start, clip.length)).collect::<Vec<_>>(), [(1_000, 400), (1_000, 400), (1_000, 250)]);
        assert_eq!(
            clips
                .iter()
                .map(|clip| match clip.content {
                    ClipContent::Audio { offset, .. } => offset,
                    _ => panic!("audio"),
                })
                .collect::<Vec<_>>(),
            [0, 400, 800]
        );
        assert_eq!(clips.iter().filter(|clip| !clip.muted).count(), 1, "only the last pass is active");
        assert!(clips.last().is_some_and(|clip| !clip.muted));

        let mut on = Engine::default();
        let vox = armed(&mut on, "Vox", "mono", "In 1");
        assert_eq!(add_recording(&mut on, 1_000, vec![(vox, path.clone())], Some(400)).len(), 3);
        assert_eq!(on.session().track(vox).unwrap().playlists.len(), 3, "with the option back on, each pass gets its own playlist");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn colored_loop_passes_keep_distinct_playlist_colors_after_reopen() {
        let dir = std::env::temp_dir().join(format!("soundcraft-colored-loop-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut e = Engine::default();
        let track = armed(&mut e, "Vox", "mono", "In 1");
        let original_track_color = e.session().track(track).unwrap().color;
        let first = dir.join("Audio Files/Vox_01.wav");
        let second = take_part(&first, 2);
        write_take(&first, 600);
        write_take(&second, 600);
        assert_eq!(e.execute("options.color_loop_takes", &json!({"value": true})).unwrap()["value"], true);
        let take = Take { track, path: first.clone(), channels: 1, split_mono: false };
        let plan = Recording { start: 1_000, pass: Some(400), punch: None, rate: 48_000, takes: vec![take], regions: Vec::new() };
        let clips = place_recording(&mut e, &plan, vec![(track, first), (track, second)]);
        assert_eq!(clips.len(), 4);
        let colors = |session: &Session| {
            let t = session.track(track).unwrap();
            assert_eq!((t.color, t.active_playlist), (original_track_color, 2));
            assert_eq!(t.playlists.iter().map(|p| p.clips.len()).collect::<Vec<_>>(), [1, 2, 1]);
            t.playlists
                .iter()
                .map(|playlist| {
                    let color = playlist.clips[0].color.expect("an opt-in take has a color");
                    assert!(playlist.clips.iter().all(|clip| clip.color == Some(color)));
                    color
                })
                .collect::<Vec<_>>()
        };
        let initial = colors(e.session());
        assert_eq!(initial.iter().collect::<std::collections::HashSet<_>>().len(), 3);
        for pair in initial.windows(2) {
            assert!(pair[0].iter().zip(pair[1]).map(|(&a, b)| u32::from(a.abs_diff(b))).sum::<u32>() > 100);
        }
        let path = dir.join("Loop Takes.scraft");
        e.execute("session.save_as", &json!({"path": path})).unwrap();
        assert!(super::super::open_session(&mut e, &path).unwrap().is_empty());
        assert_eq!(colors(e.session()), initial);
        assert!(e.session().edit.flag("options.color_loop_takes"));

        let single = dir.join("Audio Files/Vox_Single.wav");
        write_take(&single, 100);
        let clips = add_recording(&mut e, 2_000, vec![(track, single)], None);
        assert_eq!(clips.len(), 1);
        assert_eq!(e.session().find_clip(clips[0]).unwrap().1.color, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn punching_in_keeps_the_material_around_the_punch_range() {
        let dir = std::env::temp_dir().join(format!("soundcraft-punch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut e = Engine::default();
        let vox = armed(&mut e, "Vox", "mono", "In 1");
        let base = dir.join("Audio Files/Base.wav");
        let take = dir.join("Audio Files/Take.wav");
        write_take(&base, 3_000);
        write_take(&take, 1_000);
        add_recording(&mut e, 0, vec![(vox, base)], None);
        let plan = Recording {
            start: 1_000,
            pass: None,
            punch: Some(Range::new(1_400, 1_600)),
            rate: 48_000,
            takes: vec![Take { track: vox, path: take.clone(), channels: 1, split_mono: false }],
            regions: Vec::new(),
        };
        place_recording(&mut e, &plan, vec![(vox, take)]);
        let clips: Vec<_> = e.session().track(vox).unwrap().clips().iter().map(|c| (c.start, c.length, c.source_offset())).collect();
        assert_eq!(clips, vec![(0, 1_400, 0), (1_400, 200, 400), (1_600, 1_400, 1_600)]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_punch_that_misses_the_take_leaves_the_session_alone() {
        let dir = std::env::temp_dir().join(format!("soundcraft-punch-miss-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut e = Engine::default();
        let vox = armed(&mut e, "Vox", "mono", "In 1");
        let take = dir.join("Audio Files/Take.wav");
        write_take(&take, 1_000);
        let shared = add_source(
            e.session_mut(),
            "Take",
            AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.0; 100]] },
            Some(&take.to_string_lossy()),
            FileFormat::Wav,
        );
        let sources = e.session().sources.len();
        let pool = e.session().pool.len();
        let plan = Recording {
            start: 1_000,
            pass: None,
            punch: Some(Range::new(5_000, 6_000)),
            rate: 48_000,
            takes: vec![Take { track: vox, path: take.clone(), channels: 1, split_mono: false }],
            regions: Vec::new(),
        };
        let placed = place_recording(&mut e, &plan, vec![(vox, take)]);
        assert!(placed.is_empty());
        assert_eq!(e.session().sources.len(), sources);
        assert_eq!(e.session().pool.len(), pool);
        assert!(e.session().sources.iter().any(|x| x.id == shared));
        assert!(e.session().pool.contains(shared));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The clips on `vox`'s playlists, by playlist: (source file, start, length, offset in the file).
    fn passes(e: &Engine, vox: TrackId) -> Vec<Vec<(String, Samples, Samples, Samples)>> {
        let s = e.session();
        let file = |c: &Clip| s.sources.iter().find(|x| Some(x.id) == c.source()).map(|x| x.name.clone()).unwrap_or_default();
        let t = s.track(vox).unwrap();
        t.playlists.iter().map(|p| p.clips.iter().map(|c| (file(c), c.start, c.length, c.source_offset())).collect()).collect()
    }

    /// A take the recorder went on with in more files lands end to end, every frame in place; a
    /// punch keeps the part of each file inside it, and a file it keeps nothing of isn't added.
    #[test]
    fn a_take_in_several_files_lands_end_to_end() {
        let dir = std::env::temp_dir().join(format!("soundcraft-take-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let first = dir.join("Audio Files/Vox_01.wav");
        let files = [first.clone(), take_part(&first, 2), take_part(&first, 3)];
        assert_eq!(files[2], dir.join("Audio Files/Vox_01-3.wav"));
        for (f, frames) in files.iter().zip([1_000, 1_000, 500]) {
            write_take(f, frames);
        }
        let mut e = Engine::default();
        let vox = armed(&mut e, "Vox", "mono", "In 1");
        let takes: Vec<_> = files.iter().map(|f| (vox, f.clone())).collect();
        assert_eq!(add_recording(&mut e, 1_000, takes.clone(), None).len(), 3);
        let all = |n: &str, start, len| (n.to_string(), start, len, 0);
        assert_eq!(passes(&e, vox), [vec![all("Vox_01", 1_000, 1_000), all("Vox_01-2", 2_000, 1_000), all("Vox_01-3", 3_000, 500)]]);
        e.execute("edit.undo", &json!({})).unwrap();

        let sources = e.session().sources.len();
        let plan =
            Recording { start: 1_000, pass: None, punch: Some(Range::new(1_800, 2_200)), rate: 48_000, takes: Vec::new(), regions: Vec::new() };
        place_recording(&mut e, &plan, takes);
        assert_eq!(passes(&e, vox), [vec![("Vox_01".into(), 1_800, 200, 800), ("Vox_01-2".into(), 2_000, 200, 0)]]);
        assert_eq!(e.session().sources.len(), sources + 2, "the third file holds nothing inside the punch");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Loop recording: the passes run on across the take's files, a pass that spans two files
    /// becomes two clips butted on its playlist.
    #[test]
    fn loop_passes_run_on_across_a_takes_files() {
        let dir = std::env::temp_dir().join(format!("soundcraft-loop-take-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let first = dir.join("Audio Files/Vox_01.wav");
        let files = [first.clone(), take_part(&first, 2), take_part(&first, 3)];
        for (f, frames) in files.iter().zip([1_000, 1_000, 500]) {
            write_take(f, frames);
        }
        let mut e = Engine::default();
        let vox = armed(&mut e, "Vox", "mono", "In 1");
        add_recording(&mut e, 1_000, files.iter().map(|f| (vox, f.clone())).collect(), Some(800));
        let clip = |n: &str, start, len, at| (n.to_string(), start, len, at);
        assert_eq!(
            passes(&e, vox),
            [
                vec![clip("Vox_01", 1_000, 800, 0)],
                vec![clip("Vox_01", 1_000, 200, 800), clip("Vox_01-2", 1_200, 600, 0)],
                vec![clip("Vox_01-2", 1_000, 400, 600), clip("Vox_01-3", 1_400, 400, 0)],
                vec![clip("Vox_01-3", 1_000, 100, 400)],
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A mono take file of `frames` samples that all hold `value`, so a test can tell which file a
    /// clip plays.
    fn write_take_of(path: &Path, frames: usize, value: f32) {
        let mut bytes = craft_audio::wav_float_header(48_000, 1, frames as u64).unwrap();
        bytes.extend((0..frames).flat_map(|_| value.to_le_bytes()));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    /// The value the first sample of each clip on `vox`'s playlists plays, pass by pass.
    fn heard(e: &Engine, vox: TrackId) -> Vec<Vec<f32>> {
        let s = e.session();
        let t = s.track(vox).unwrap();
        let first = |c: &Clip| {
            let audio = c.source().and_then(|id| s.pool.get(id)).unwrap();
            audio.buffer.channels[0][usize::try_from(c.source_offset()).unwrap()]
        };
        t.playlists.iter().map(|p| p.clips.iter().map(first).collect()).collect()
    }

    /// Each clip plays the file it was cut from, at the right place in it, with or without a
    /// punch: three files of different lengths and contents in order.
    #[test]
    fn each_clip_of_a_take_plays_its_own_file() {
        let dir = std::env::temp_dir().join(format!("soundcraft-take-audio-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let first = dir.join("Audio Files/Vox_01.wav");
        let files = [first.clone(), take_part(&first, 2), take_part(&first, 3)];
        for (f, (frames, v)) in files.iter().zip([(1_000, 0.1), (700, 0.2), (400, 0.3)]) {
            write_take_of(f, frames, v);
        }
        let mut e = Engine::default();
        let vox = armed(&mut e, "Vox", "mono", "In 1");
        let takes: Vec<_> = files.iter().map(|f| (vox, f.clone())).collect();
        add_recording(&mut e, 0, takes.clone(), None);
        assert_eq!(heard(&e, vox), [vec![0.1, 0.2, 0.3]]);
        assert_eq!(passes(&e, vox)[0].iter().map(|c| (c.1, c.2)).collect::<Vec<_>>(), [(0, 1_000), (1_000, 700), (1_700, 400)]);
        e.execute("edit.undo", &json!({})).unwrap();
        // a punch over the second and third files: only they are read and placed
        let sources = e.session().sources.len();
        let plan = Recording { start: 0, pass: None, punch: Some(Range::new(1_500, 1_900)), rate: 48_000, takes: Vec::new(), regions: Vec::new() };
        place_recording(&mut e, &plan, takes);
        assert_eq!(heard(&e, vox), [vec![0.2, 0.3]]);
        assert_eq!(passes(&e, vox), [vec![("Vox_01-2".into(), 1_500, 200, 500), ("Vox_01-3".into(), 1_700, 200, 0)]]);
        assert_eq!(e.session().sources.len(), sources + 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The take ends at a file that can't be read: the files after it are not placed, since where
    /// they go depends on its length. So with a punch, where only the files' lengths are read first.
    #[test]
    fn a_take_ends_at_a_file_that_cant_be_read() {
        let dir = std::env::temp_dir().join(format!("soundcraft-take-unreadable-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let first = dir.join("Audio Files/Vox_01.wav");
        let files = [first.clone(), take_part(&first, 2), take_part(&first, 3)];
        write_take_of(&files[0], 1_000, 0.1);
        std::fs::write(&files[1], b"not a wave file").unwrap();
        write_take_of(&files[2], 500, 0.3);
        let mut e = Engine::default();
        let vox = armed(&mut e, "Vox", "mono", "In 1");
        let takes: Vec<_> = files.iter().map(|f| (vox, f.clone())).collect();
        add_recording(&mut e, 0, takes.clone(), None);
        assert_eq!(heard(&e, vox), [vec![0.1]]);
        e.execute("edit.undo", &json!({})).unwrap();
        let plan = Recording { start: 0, pass: None, punch: Some(Range::new(500, 5_000)), rate: 48_000, takes: Vec::new(), regions: Vec::new() };
        place_recording(&mut e, &plan, takes);
        assert_eq!(passes(&e, vox), [vec![("Vox_01".into(), 500, 500, 500)]]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A loop pass longer than a file runs on across three of them: three clips butted on one
    /// playlist.
    #[test]
    fn a_pass_runs_on_across_three_files() {
        let dir = std::env::temp_dir().join(format!("soundcraft-take-three-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let first = dir.join("Audio Files/Vox_01.wav");
        let files = [first.clone(), take_part(&first, 2), take_part(&first, 3), take_part(&first, 4)];
        for (f, v) in files.iter().zip([0.1, 0.2, 0.3, 0.4]) {
            write_take_of(f, 300, v);
        }
        let mut e = Engine::default();
        let vox = armed(&mut e, "Vox", "mono", "In 1");
        add_recording(&mut e, 0, files.iter().map(|f| (vox, f.clone())).collect(), Some(800));
        let clip = |n: &str, start, len, at| (n.to_string(), start, len, at);
        assert_eq!(passes(&e, vox)[0], [clip("Vox_01", 0, 300, 0), clip("Vox_01-2", 300, 300, 0), clip("Vox_01-3", 600, 200, 0)]);
        assert_eq!(heard(&e, vox)[0], [0.1, 0.2, 0.3]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// With a punch, a file is decoded only if the punch keeps some of it: one outside it is never
    /// read (here it no longer exists, and nothing is reported). One inside it that can't be decoded
    /// ends the take there, as an unreadable file does, and says why.
    #[test]
    fn a_punch_decodes_only_the_files_it_keeps() {
        let dir = std::env::temp_dir().join(format!("soundcraft-take-lazy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let first = dir.join("Audio Files/Vox_01.wav");
        let files = [first.clone(), take_part(&first, 2), take_part(&first, 3)];
        for (f, v) in files.iter().zip([0.1, 0.2, 0.3]) {
            write_take_of(f, 300, v);
        }
        let mut e = Engine::default();
        let vox = armed(&mut e, "Vox", "mono", "In 1");
        let measured = |f: &PathBuf| measure_take_file(f, 48_000).unwrap();
        let mut take: Vec<_> = files.iter().map(measured).collect();
        std::fs::remove_file(&files[2]).unwrap();
        let (clips, problems) = place_take(e.session_mut(), vox, std::mem::take(&mut take), 0, None, Some(Range::new(100, 500)), 0, &[]);
        assert_eq!((clips.len(), problems), (2, Vec::<String>::new()), "the third file is outside the punch: never read");
        assert_eq!(heard(&e, vox), [vec![0.1, 0.2]]);

        let mut e = Engine::default();
        let vox = armed(&mut e, "Vox", "mono", "In 1");
        write_take_of(&files[2], 300, 0.3);
        let take: Vec<_> = files.iter().map(measured).collect();
        std::fs::remove_file(&files[1]).unwrap();
        let (clips, problems) = place_take(e.session_mut(), vox, take, 0, None, Some(Range::new(100, 800)), 0, &[]);
        assert_eq!(clips.len(), 1, "the take ends at the file that can't be decoded");
        assert!(problems.len() == 1 && problems[0].contains("Vox_01-2.wav"), "{problems:?}");
        assert_eq!(heard(&e, vox), [vec![0.1]]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A take file holds what can be placed and opened again: the import limit at the session's
    /// rate, and at another rate also no more than a conversion keeps per channel.
    #[test]
    fn a_take_file_holds_what_the_session_can_read_back() {
        let (import, converted) = (MAX_IMPORT_SAMPLES as u64, soundcraft_dsp::offline::MAX_OFFLINE_SAMPLES as u64);
        assert_eq!(take_file_samples(48_000, 48_000), import);
        assert_eq!(take_file_samples(96_000, 48_000), converted * 2);
        assert_eq!(take_file_samples(44_100, 48_000), converted * 44_100 / 48_000);
        assert_eq!(take_file_samples(192_000, 8_000), import);
        assert_eq!(take_part(Path::new("/s/Audio Files/Gtr_12.wav"), 2), Path::new("/s/Audio Files/Gtr_12-2.wav"));
    }

    #[test]
    fn a_take_shows_the_pass_under_way_within_the_punch_while_it_records() {
        assert_eq!(live_span(1_000, None, None, 0), None);
        assert_eq!(live_span(1_000, None, None, 500), Some((1_000, Range::new(1_000, 1_500))));
        assert_eq!(live_span(1_000, Some(400), None, 900), Some((200, Range::new(1_000, 1_100))));
        assert_eq!(live_span(1_000, Some(400), None, 800), None);
        let punch = Some(Range::new(1_200, 1_400));
        assert_eq!(live_span(1_000, None, punch, 150), None);
        assert_eq!(live_span(1_000, None, punch, 500), Some((1_000, Range::new(1_200, 1_400))));
    }
}
