//! Scope-aware, session-independent stem analysis and explicit placement of retained results.
use crate::cmd::{CommandSpec, always, bad, position_param, track_param};
use crate::{Engine, EngineError, Result, cmd, io};
use craft_audio::AudioBuffer;
use serde_json::{Value, json};
use soundcraft_dsp::stem_model;
use soundcraft_model::{ChannelFormat, Clip, FileFormat, Session, TrackId, TrackKind};
use soundcraft_time::{MAX_POSITION, Range, Samples};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

pub const NAMES: [&str; 3] = ["Tonal", "Transient", "Residual"];
const ANALYZE: &str = "stem.separate";
const COMMIT: &str = "stem.place";

pub enum Input {
    Track { track: TrackId, span: Range },
    File(PathBuf),
}

pub struct Results {
    pub generation: u64,
    pub origin: Option<Samples>,
    pub source: String,
    pub sample_rate: u32,
    stems: [AudioBuffer; 3],
}

impl Results {
    pub fn frames(&self) -> usize {
        self.stems[0].frames()
    }

    pub fn stem(&self, index: usize) -> Option<&AudioBuffer> {
        self.stems.get(index)
    }

    /// Mix a subset from one common sample origin. Does not touch the document or history.
    pub fn audition(&self, mask: u8, from: usize) -> Option<AudioBuffer> {
        let first = (0..3).find(|&index| mask & (1 << index) != 0)?;
        let mut channels = self.stems[first].channels.iter().map(|ch| ch.get(from..).unwrap_or(&[]).to_vec()).collect::<Vec<_>>();
        if from >= self.frames() {
            return None;
        }
        for index in first + 1..3 {
            if mask & (1 << index) != 0 {
                for (out, other) in channels.iter_mut().zip(&self.stems[index].channels) {
                    for (out, other) in out.iter_mut().zip(other.iter().skip(from)) {
                        *out += *other;
                    }
                }
            }
        }
        Some(AudioBuffer { sample_rate: self.sample_rate, channels })
    }

    fn report(&self) -> Value {
        json!({"generation":self.generation,"origin":self.origin,"source":self.source,"sample_rate":self.sample_rate,
            "frames":self.frames(),"channels":self.stems[0].channels.len(),"stems":NAMES})
    }
}

pub fn input(e: &Engine, p: &Value) -> Result<Input> {
    if let Some(path) = p.get("path") {
        let Some(path) = path.as_str().filter(|path| !path.trim().is_empty()) else {
            return Err(bad(ANALYZE, "choose an audio file"));
        };
        if p.get("track").is_some() || p.get("start").is_some() || p.get("end").is_some() {
            return Err(bad(ANALYZE, "choose a file or a timeline selection, not both"));
        }
        return Ok(Input::File(PathBuf::from(path)));
    }
    let track = track_param(e, ANALYZE, p, "track")?
        .or_else(|| {
            let tracks = &e.session().edit.selected_tracks;
            if let [track] = tracks.as_slice() { Some(*track) } else { None }
        })
        .ok_or_else(|| bad(ANALYZE, "select exactly one audio track and a timeline range"))?;
    let session = e.session();
    let span = Range::new(
        position_param(e, ANALYZE, p, "start")?.unwrap_or(session.edit.selection.start),
        position_param(e, ANALYZE, p, "end")?.unwrap_or(session.edit.selection.end),
    );
    let selected = session
        .track(track)
        .filter(|t| t.kind == TrackKind::Audio && !t.inactive && matches!(t.format, ChannelFormat::Mono | ChannelFormat::Stereo))
        .ok_or_else(|| bad(ANALYZE, "select an active mono or stereo audio track"))?;
    if span.is_empty()
        || span.start < 0
        || span.end > MAX_POSITION
        || !selected.clips().iter().any(|c| !c.muted && c.is_audio() && c.range().overlaps(&span))
    {
        return Err(bad(ANALYZE, "select a nonempty timeline range containing audio"));
    }
    limit(span.len() as usize, selected.format.channels())?;
    Ok(Input::Track { track, span })
}

fn limit(frames: usize, channels: usize) -> Result<()> {
    if channels == 0 || channels > 2 || frames == 0 || frames > stem_model::MAX_PCM_SAMPLES / channels {
        return Err(bad(ANALYZE, "the stem model needs a nonempty mono or stereo excerpt of at most eight million channel samples"));
    }
    Ok(())
}

pub fn analyze(s: &Session, input: Input, canceled: impl Fn() -> bool) -> Result<Option<Results>> {
    let (source, origin, audio) = match input {
        Input::Track { track, span } => {
            let selected = s
                .track(track)
                .filter(|t| t.kind == TrackKind::Audio && !t.inactive && matches!(t.format, ChannelFormat::Mono | ChannelFormat::Stereo))
                .ok_or_else(|| bad(ANALYZE, "select an active mono or stereo audio track"))?;
            if span.is_empty()
                || span.start < 0
                || span.end > MAX_POSITION
                || !selected.clips().iter().any(|c| !c.muted && c.is_audio() && c.range().overlaps(&span))
            {
                return Err(bad(ANALYZE, "select a nonempty timeline range containing audio"));
            }
            limit(span.len() as usize, selected.format.channels())?;
            if canceled() {
                return Ok(None);
            }
            let Some(channels) = soundcraft_mix::render_track_selection_cancelable(s, track, span, &canceled) else {
                if canceled() {
                    return Ok(None);
                }
                return Err(bad(ANALYZE, "could not render that audio selection"));
            };
            (selected.name.clone(), Some(span.start), AudioBuffer { sample_rate: s.sample_rate.hz(), channels })
        }
        Input::File(path) => {
            let Some(audio) = io::decode_stem_file(&path, &canceled)? else { return Ok(None) };
            let name = path.file_stem().and_then(|name| name.to_str()).unwrap_or("Audio").to_owned();
            (name, None, audio)
        }
    };
    limit(audio.frames(), audio.channels.len())?;
    let sample_rate = audio.sample_rate;
    let Some(stems) = stem_model::separate(&audio.channels, sample_rate, &canceled) else {
        if canceled() {
            return Ok(None);
        }
        return Err(bad(ANALYZE, "the selected audio could not be separated"));
    };
    Ok(Some(Results { generation: 0, origin, source, sample_rate, stems: stems.map(|channels| AudioBuffer { sample_rate, channels }) }))
}

impl Engine {
    pub fn stem_results(&self) -> Option<&Arc<Results>> {
        self.stem_results.as_ref()
    }

    pub fn install_stem_results(&mut self, mut results: Results) {
        self.stem_generation = self.stem_generation.wrapping_add(1);
        results.generation = self.stem_generation;
        self.stem_results = Some(Arc::new(results));
    }
}

pub(crate) fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(query "stem.separate", "Separate Audio into Stems", [], None, "{track?, start?, end?} or {path}; does not change the session", always, analyze_command),
        cmd!(query "stem.results", "Inspect Stem Results", [], None, "{}", always, |e, _| Ok(e.stem_results().map_or(Value::Null,|results| results.report()))),
        cmd!(query "stem.clear", "Clear Stem Results", [], None, "{}", always, |e,_| {
            e.stem_results = None;
            Ok(json!({"cleared":true}))
        }),
        cmd!(
            "stem.place",
            "Place Separated Stems",
            [],
            None,
            "{generation?, stems?: [0|1|2], at?, tracks?: [existing audio track IDs]}; otherwise creates tracks",
            always,
            place
        ),
    ]
}

fn analyze_command(e: &mut Engine, p: &Value) -> Result<Value> {
    let spec = input(e, p)?;
    let results = analyze(e.session(), spec, || false)?.ok_or_else(|| EngineError::Io("Stem analysis was canceled".into()))?;
    e.install_stem_results(results);
    Ok(e.stem_results().map_or(Value::Null, |results| results.report()))
}

fn indices(p: &Value) -> Result<Vec<usize>> {
    let Some(list) = p.get("stems") else {
        return Ok(vec![0, 1, 2]);
    };
    let list = list.as_array().filter(|list| !list.is_empty() && list.len() <= 3).ok_or_else(|| bad(COMMIT, "choose one to three results"))?;
    let mut picked = Vec::with_capacity(list.len());
    for value in list {
        let index = value.as_u64().filter(|&n| n < 3).ok_or_else(|| bad(COMMIT, "choose a valid stem index"))? as usize;
        if picked.contains(&index) {
            return Err(bad(COMMIT, "each stem may be placed only once per operation"));
        }
        picked.push(index);
    }
    Ok(picked)
}

fn targets(s: &Session, p: &Value, count: usize, channels: usize) -> Result<Option<Vec<TrackId>>> {
    let Some(list) = p.get("tracks") else { return Ok(None) };
    let list = list.as_array().filter(|list| list.len() == count).ok_or_else(|| bad(COMMIT, "supply one existing track for each stem"))?;
    let mut used = BTreeSet::new();
    let mut result = Vec::with_capacity(count);
    for value in list {
        let id = value.as_u64().map(TrackId).ok_or_else(|| bad(COMMIT, "target tracks must be track IDs"))?;
        if !used.insert(id)
            || !s.track(id).is_some_and(|track| {
                track.kind == TrackKind::Audio && !track.frozen && track.format.channels() == channels && track.playlist().is_some()
            })
        {
            return Err(bad(COMMIT, "choose different unfrozen audio tracks with the matching channel count"));
        }
        result.push(id);
    }
    Ok(Some(result))
}

fn place(e: &mut Engine, p: &Value) -> Result<Value> {
    let results = e.stem_results().cloned().ok_or_else(|| bad(COMMIT, "separate audio first"))?;
    if p.get("generation").is_some_and(|v| v.as_u64() != Some(results.generation)) {
        return Err(bad(COMMIT, "those stem results have been replaced"));
    }
    let selected = indices(p)?;
    let s = e.session();
    let at = position_param(e, COMMIT, p, "at")?.unwrap_or_else(|| results.origin.unwrap_or(s.edit.selection.start));
    let upper = (results.frames() as u128 * u128::from(s.sample_rate.hz())).div_ceil(u128::from(results.sample_rate)) + 8;
    if at < 0 || at > MAX_POSITION || upper > (MAX_POSITION - at) as u128 {
        return Err(bad(COMMIT, "the placed stems would extend outside the supported timeline"));
    }
    if upper > stem_model::MAX_PCM_SAMPLES as u128 {
        return Err(bad(COMMIT, "the resampled stems would exceed the supported size"));
    }
    let channels = results.stems[0].channels.len();
    let targets = targets(s, p, selected.len(), channels)?;
    let s = e.session_mut();
    let mut created = Vec::with_capacity(selected.len());
    for (index, which) in selected.into_iter().enumerate() {
        let label = format!("{} - {}", results.source, NAMES[which]);
        let track = targets
            .as_ref()
            .map(|tracks| tracks[index])
            .unwrap_or_else(|| s.add_track(TrackKind::Audio, ChannelFormat::for_channels(channels), Some(&label)));
        let source = io::add_source(s, &label, results.stems[which].clone(), None, FileFormat::Wav);
        let frames = s.pool.get(source).map_or(0, |audio| audio.frames()) as Samples;
        if frames == 0 {
            return Err(bad(COMMIT, "the resampled stem is empty"));
        }
        let clip = Clip::audio(s.new_clip_id(), &label, source, 0, at, frames);
        let id = clip.id;
        crate::edit::place_clip(s, track, clip);
        created.push(json!({"track":track,"clip":id,"stem":which,"at":at,"length":frames}));
    }
    Ok(json!({"placed":created,"at":at}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> AudioBuffer {
        let wave = (0..9_600)
            .map(|t| 0.24 * (std::f32::consts::TAU * 750.0 * t as f32 / 48_000.0).sin() + if [2_737, 4_511, 7_567].contains(&t) { 0.62 } else { 0.0 })
            .collect();
        AudioBuffer { sample_rate: 48_000, channels: vec![wave] }
    }

    #[test]
    fn stem_selection_stays_intact_and_three_aligned_tracks_undo_together() {
        let mut s = Session::default();
        let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Original mix"));
        let source = io::add_source(&mut s, "Original mix", fixture(), None, FileFormat::Wav);
        let clip = Clip::audio(s.new_clip_id(), "Original mix", source, 0, 1200, 9600);
        let id = clip.id;
        crate::edit::place_clip(&mut s, track, clip);
        s.edit.selected_tracks = vec![track];
        let span = Range::new(1600, 10_000);
        s.edit.selection = span;
        let mut e = Engine::new(s);
        let report = e.execute("stem.separate", &json!({})).unwrap();
        assert_eq!((report["origin"].as_i64(), report["frames"].as_i64()), (Some(span.start), Some(span.len())));
        assert_eq!(e.session().edit.selection, span);
        assert_eq!(e.session().tracks.len(), 1);
        assert!(!e.can_undo());
        assert_eq!(e.session().find_clip(id).unwrap().1.range(), Range::new(1200, 10_800));
        let results = e.stem_results().unwrap().clone();
        let reconstructed = results.audition(7, 0).unwrap();
        let dry = soundcraft_mix::render_track_selection(e.session(), track, span).unwrap();
        assert!(reconstructed.channels[0].iter().zip(&dry[0]).all(|(a, b)| (a - b).abs() < 1e-6));
        let placed = e.execute("stem.place", &json!({"generation":report["generation"]})).unwrap();
        assert_eq!(e.session().tracks.len(), 4);
        for (index, entry) in placed["placed"].as_array().unwrap().iter().enumerate() {
            let target = TrackId(entry["track"].as_u64().unwrap());
            let clip = &e.session().track(target).unwrap().clips()[0];
            assert_eq!(clip.range(), span);
            let stored = &e.session().pool.get(clip.source().unwrap()).unwrap().buffer;
            assert_eq!(clip.source_offset(), 0);
            assert_eq!(stored.channels, results.stem(index).unwrap().channels);
        }
        assert!(e.undo());
        assert_eq!(e.session().tracks.len(), 1);
        assert_eq!(e.session().find_clip(id).unwrap().0, track);
        assert_eq!(e.session().edit.selection, span);
        assert!(!e.can_undo());
    }

    #[test]
    fn stem_file_needs_no_project_and_placed_audio_survives_cache_clear_and_reopen() {
        struct FixtureDir(PathBuf);
        impl Drop for FixtureDir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let dir = FixtureDir(std::env::temp_dir().join(format!("sc-stem-reopen-{}", std::process::id())));
        std::fs::create_dir_all(&dir.0).unwrap();
        let source_file = dir.0.join("Original mix.wav");
        std::fs::write(&source_file, craft_audio::encode(&fixture(), &craft_audio::EncodeOptions::default()).unwrap()).unwrap();
        let params = json!({"path":source_file});
        let mut e = Engine::default();
        let first = e.execute("stem.separate", &params).unwrap();
        assert_eq!(first["origin"], Value::Null);
        assert_eq!(first["frames"], 9600);
        assert_eq!(first["stems"], json!(NAMES));
        assert!(e.path.is_none() && e.session().tracks.is_empty() && e.session().sources.is_empty() && !e.can_undo());
        let at = 3050;
        let placement = e.execute("stem.place", &json!({"stems":[0],"at":at})).unwrap();
        let track = TrackId(placement["placed"][0]["track"].as_u64().unwrap());
        let span = Range::new(at, at + 9600);
        let expected = soundcraft_mix::render_track_selection(e.session(), track, span).unwrap();
        assert!(expected[0].iter().any(|&s| s.abs() > 0.15));
        e.execute("stem.clear", &json!({})).unwrap();
        assert_eq!(e.execute("stem.results", &json!({})).unwrap(), Value::Null);
        assert_eq!(e.undo_history().len(), 1);

        let path = dir.0.join("Placed.scraft");
        io::save_session(&mut e, path.to_str().unwrap()).unwrap();
        drop(e);
        let mut reopened = Engine::default();
        assert!(io::open_session(&mut reopened, &path).unwrap().is_empty());
        assert!(reopened.stem_results().is_none());
        let actual = soundcraft_mix::render_track_selection(reopened.session(), track, span).unwrap();
        assert_eq!(actual[0].len(), expected[0].len());
        assert!(actual[0].iter().zip(&expected[0]).all(|(a, b)| (a - b).abs() < 1e-5));
        let newer = reopened.execute("stem.separate", &params).unwrap();
        assert_eq!(newer["frames"], 9600);
        assert_eq!(reopened.session().tracks.len(), 1);
        assert!(!reopened.can_undo());
    }
}
