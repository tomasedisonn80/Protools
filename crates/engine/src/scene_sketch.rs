//! Standalone scene-based sketches: a grid of audio cells that plays independently of the edit
//! timeline. A sketch is its own documented `.scsketch` file; launching a cell or scene asks the
//! playback host to play a temporary session snapshot, so the edit document gains no clips.
use crate::cmd::{CommandSpec, always, bad, str_param};
use crate::{Engine, Result, TransportRequest, cmd, edit, io};
use craft_audio::AudioBuffer;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use soundcraft_model::{ChannelFormat, Clip, FileFormat, TrackId, TrackKind};
use soundcraft_time::{SampleRate, Samples};
use std::path::{Path, PathBuf};

pub const EXTENSION: &str = "scsketch";
const SCHEMA: u32 = 1;
const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_TRACKS: usize = 64;
const MAX_SCENES: usize = 128;
const MAX_SECONDS: f64 = 600.0;
const DEFAULT_TRACKS: [&str; 3] = ["Drums", "Bass", "Keys"];
const DEFAULT_SCENES: [&str; 3] = ["Scene 1", "Scene 2", "Scene 3"];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SketchCell {
    pub name: String,
    /// Mono samples at the sketch's sample rate. Empty cells are represented by `None`.
    pub samples: Vec<f32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SketchScene {
    pub name: String,
    /// One cell per track, in track order.
    pub cells: Vec<Option<SketchCell>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SceneSketch {
    pub schema: u32,
    pub name: String,
    pub sample_rate: u32,
    pub tempo_bpm: f64,
    pub beats_per_bar: u32,
    pub quantum_beats: u32,
    /// Length of one scene in bars when scenes are arranged into a sequence.
    pub scene_bars: u32,
    pub tracks: Vec<String>,
    pub scenes: Vec<SketchScene>,
    /// Scene indices in playback order. Repeated indices repeat that scene.
    pub sequence: Vec<usize>,
    /// Number of complete passes through `sequence`.
    pub repeats: u32,
}

impl SceneSketch {
    pub fn new(name: &str, sample_rate: u32) -> Self {
        let tracks = DEFAULT_TRACKS.iter().map(|name| (*name).to_owned()).collect::<Vec<_>>();
        let scenes = DEFAULT_SCENES.iter().map(|name| SketchScene { name: (*name).to_owned(), cells: vec![None; tracks.len()] }).collect();
        Self {
            schema: SCHEMA,
            name: if name.trim().is_empty() { "Untitled Sketch".into() } else { name.trim().into() },
            sample_rate,
            tempo_bpm: 120.0,
            beats_per_bar: 4,
            quantum_beats: 4,
            scene_bars: 4,
            tracks,
            scenes,
            sequence: Vec::new(),
            repeats: 1,
        }
    }

    fn validate(&self, path: &Path) -> Result<()> {
        let problem = if self.schema != SCHEMA {
            Some(format!("unsupported sketch schema {}", self.schema))
        } else if self.name.trim().is_empty() || self.name.len() > 256 {
            Some("sketch name must be 1 to 256 bytes".into())
        } else if SampleRate::new(self.sample_rate).is_err() {
            Some("invalid sketch sample rate".into())
        } else if !self.tempo_bpm.is_finite() || !(20.0..=999.0).contains(&self.tempo_bpm) {
            Some("sketch tempo must be between 20 and 999 BPM".into())
        } else if self.beats_per_bar == 0 || self.beats_per_bar > 32 {
            Some("beats per bar must be 1 to 32".into())
        } else if self.quantum_beats == 0 || self.quantum_beats > 32 {
            Some("quantum must be 1 to 32 beats".into())
        } else if self.scene_bars == 0 || self.scene_bars > 1024 {
            Some("scene length must be 1 to 1024 bars".into())
        } else if self.tracks.is_empty() || self.tracks.len() > MAX_TRACKS {
            Some(format!("sketch needs 1 to {MAX_TRACKS} tracks"))
        } else if self.tracks.iter().any(|name| name.trim().is_empty() || name.len() > 256) {
            Some("track names must be 1 to 256 bytes".into())
        } else if self.scenes.is_empty() || self.scenes.len() > MAX_SCENES {
            Some(format!("sketch needs 1 to {MAX_SCENES} scenes"))
        } else if self.scenes.iter().any(|scene| scene.name.trim().is_empty() || scene.name.len() > 256) {
            Some("scene names must be 1 to 256 bytes".into())
        } else if self.scenes.iter().any(|scene| scene.cells.len() != self.tracks.len()) {
            Some("every scene must have one cell per track".into())
        } else if self.sequence.iter().any(|scene| *scene >= self.scenes.len()) {
            Some("sequence names an unknown scene".into())
        } else if self.repeats == 0 || self.repeats > 128 {
            Some("sequence repeat count must be 1 to 128".into())
        } else if self.scenes.iter().flat_map(|scene| &scene.cells).flatten().any(|cell| {
            cell.name.trim().is_empty()
                || cell.name.len() > 256
                || cell.samples.len() as f64 > self.sample_rate as f64 * MAX_SECONDS
                || cell.samples.iter().any(|sample| !sample.is_finite())
        }) {
            Some("a cell has an invalid name, length or sample".into())
        } else {
            None
        };
        problem.map_or(Ok(()), |why| Err(bad("scene.open", format!("{}: {why}", path.display()))))
    }

    pub fn cell(&self, scene: usize, track: usize) -> Option<&SketchCell> {
        self.scenes.get(scene)?.cells.get(track)?.as_ref()
    }

    fn beats_samples(&self) -> f64 {
        self.sample_rate as f64 * 60.0 / self.tempo_bpm
    }

    pub fn quantum_samples(&self) -> Samples {
        (self.beats_samples() * f64::from(self.quantum_beats)).round().max(1.0) as Samples
    }

    pub fn bar_samples(&self) -> Samples {
        (self.beats_samples() * f64::from(self.beats_per_bar)).round().max(1.0) as Samples
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SceneLaunch {
    pub scene: Option<usize>,
    pub cells: Vec<(usize, usize)>,
    pub at: Samples,
    pub sequence: Option<SequenceLaunch>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SequenceLaunch {
    pub order: Vec<usize>,
    pub repeats: u32,
    pub length: Samples,
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            noundo "scene.new",
            "New Sketch",
            ["File"],
            None,
            "{name?, tracks?: [string], scenes?: [string], sample_rate?, tempo?, quantum?, scene_bars?}",
            always,
            create
        ),
        cmd!(
            noundo "scene.status",
            "Sketch Status",
            [],
            None,
            "{}",
            always,
            status_command
        ),
        cmd!(
            noundo "scene.add_tone",
            "Add Cell Clip",
            [],
            None,
            "{scene, track, frequency?: Hz, seconds?: 0.05..600, name?}",
            always,
            add_tone
        ),
        cmd!(noundo "scene.open", "Open Sketch...", ["File"], None, "{path}", always, open),
        cmd!(noundo "scene.save", "Save Sketch...", ["File"], None, "{path?} — defaults to the sketch's file", always, save),
        cmd!(
            noundo "scene.launch_cell",
            "Launch Cell",
            [],
            None,
            "{scene, track, at?: samples} — quantizes the launch to the sketch quantum",
            always,
            launch_cell
        ),
        cmd!(
            noundo "scene.launch_scene",
            "Launch Scene",
            [],
            None,
            "{scene, at?: samples} — starts every populated cell in the row together",
            always,
            launch_scene
        ),
        cmd!(noundo "scene.sequence_add", "Add Scene to Sequence", [], None, "{scene}", always, sequence_add),
        cmd!(noundo "scene.sequence_clear", "Clear Scene Sequence", [], None, "{}", always, sequence_clear),
        cmd!(noundo "scene.sequence_repeat", "Set Sequence Repeats", [], None, "{count: 1..128}", always, sequence_repeat),
        cmd!(
            noundo "scene.play_sequence",
            "Play Scene Sequence",
            [],
            None,
            "{at?: samples}",
            always,
            play_sequence
        ),
        cmd!("scene.place_cell", "Place Cell at Edit Cursor", [], None, "{scene, track, at?: samples, track_id?: TrackId}", always, place_cell),
    ]
}

fn requested_name(params: &Value, key: &str, fallback: &str) -> String {
    str_param(params, key).map(str::trim).filter(|name| !name.is_empty()).unwrap_or(fallback).to_owned()
}

fn sample_rate(params: &Value, engine: &Engine) -> Result<u32> {
    match params.get("sample_rate").and_then(Value::as_u64) {
        Some(rate) => u32::try_from(rate).ok().filter(|rate| SampleRate::new(*rate).is_ok()).ok_or_else(|| bad("scene.new", "invalid sample rate")),
        None => Ok(engine.session().sample_rate.hz()),
    }
}

fn create(engine: &mut Engine, params: &Value) -> Result<Value> {
    let rate = sample_rate(params, engine)?;
    let mut sketch = SceneSketch::new(&requested_name(params, "name", "Untitled Sketch"), rate);
    if let Some(tracks) = params.get("tracks").and_then(Value::as_array) {
        sketch.tracks = tracks
            .iter()
            .map(|name| name.as_str().map(str::trim).filter(|name| !name.is_empty()).map(str::to_owned))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| bad("scene.new", "track names must be non-empty strings"))?;
        if sketch.tracks.is_empty() {
            return Err(bad("scene.new", "give at least one track"));
        }
        for scene in &mut sketch.scenes {
            scene.cells.resize(sketch.tracks.len(), None);
        }
    }
    if let Some(scenes) = params.get("scenes").and_then(Value::as_array) {
        sketch.scenes = scenes
            .iter()
            .map(|name| {
                name.as_str()
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                    .map(|name| SketchScene { name: name.to_owned(), cells: vec![None; sketch.tracks.len()] })
            })
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| bad("scene.new", "scene names must be non-empty strings"))?;
        if sketch.scenes.is_empty() {
            return Err(bad("scene.new", "give at least one scene"));
        }
    }
    if let Some(tempo) = params.get("tempo") {
        sketch.tempo_bpm = tempo.as_f64().ok_or_else(|| bad("scene.new", "tempo must be a number"))?;
    }
    if let Some(quantum) = params.get("quantum").and_then(Value::as_u64) {
        sketch.quantum_beats = u32::try_from(quantum).map_err(|_| bad("scene.new", "quantum is too large"))?;
    }
    if let Some(bars) = params.get("scene_bars").and_then(Value::as_u64) {
        sketch.scene_bars = u32::try_from(bars).map_err(|_| bad("scene.new", "scene length is too large"))?;
    }
    sketch.validate(Path::new("<new>"))?;
    engine.set_sketch(sketch, None);
    Ok(status_value(engine))
}

fn status_command(engine: &mut Engine, _: &Value) -> Result<Value> {
    Ok(status_value(engine))
}

fn status_value(engine: &Engine) -> Value {
    let Some(sketch) = &engine.sketch else {
        return json!({"open": false});
    };
    let cells = sketch
        .scenes
        .iter()
        .enumerate()
        .flat_map(|(scene, row)| {
            row.cells.iter().enumerate().filter_map(move |(track, cell)| {
                cell.as_ref().map(|cell| {
                    json!({"scene": scene, "track": track, "name": cell.name, "length": cell.samples.len(), "seconds": cell.samples.len() as f64 / sketch.sample_rate as f64})
                })
            })
        })
        .collect::<Vec<_>>();
    json!({
        "open": true,
        "path": engine.sketch_path,
        "sketch": sketch,
        "cells": cells,
        "launch": engine.scene_launch,
    })
}

fn index(params: &Value, key: &str, command: &str, limit: usize) -> Result<usize> {
    let index = params
        .get(key)
        .and_then(Value::as_u64)
        .and_then(|value| usize::try_from(value).ok())
        .ok_or_else(|| bad(command, format!("`{key}` must be a nonnegative index")))?;
    if index >= limit {
        return Err(bad(command, format!("`{key}` {index} is out of range")));
    }
    Ok(index)
}

fn add_tone(engine: &mut Engine, params: &Value) -> Result<Value> {
    const ID: &str = "scene.add_tone";
    let Some(sketch) = engine.sketch.as_mut() else {
        return Err(bad(ID, "create or open a sketch first"));
    };
    let scene_index = index(params, "scene", ID, sketch.scenes.len())?;
    let track_index = index(params, "track", ID, sketch.tracks.len())?;
    let seconds = params.get("seconds").and_then(Value::as_f64).unwrap_or(1.0);
    if !(0.05..=MAX_SECONDS).contains(&seconds) {
        return Err(bad(ID, format!("seconds must be between 0.05 and {MAX_SECONDS}")));
    }
    let frequency = params.get("frequency").and_then(Value::as_f64).unwrap_or(440.0);
    if !(20.0..=20_000.0).contains(&frequency) {
        return Err(bad(ID, "frequency must be between 20 and 20000 Hz"));
    }
    let rate = sketch.sample_rate as f64;
    let count = (rate * seconds).round().max(1.0) as usize;
    let samples = (0..count)
        .map(|index| {
            let envelope = (index as f64 / rate * 80.0).min(1.0);
            (envelope * (std::f64::consts::TAU * frequency * index as f64 / rate).sin() * 0.2) as f32
        })
        .collect::<Vec<_>>();
    let name = requested_name(params, "name", &format!("{} {}", sketch.scenes[scene_index].name, sketch.tracks[track_index]));
    sketch.scenes[scene_index].cells[track_index] = Some(SketchCell { name: name.clone(), samples: samples.clone() });
    Ok(json!({"scene":scene_index,"track":track_index,"name":name,"length":samples.len()}))
}

fn valid_path(params: &Value, command: &str) -> Result<PathBuf> {
    let path = str_param(params, "path").filter(|path| !path.trim().is_empty()).ok_or_else(|| bad(command, "`path` is required"))?;
    let path = PathBuf::from(path);
    if path.extension().and_then(|extension| extension.to_str()).is_none_or(|extension| extension.eq_ignore_ascii_case(EXTENSION)) {
        Ok(path)
    } else {
        Err(bad(command, format!("a sketch file uses the .{EXTENSION} extension")))
    }
}

fn open(engine: &mut Engine, params: &Value) -> Result<Value> {
    let path = valid_path(params, "scene.open")?;
    let bytes = io::read_file(&path)?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(bad("scene.open", format!("{}: sketch file exceeds 64 MiB", path.display())));
    }
    let sketch: SceneSketch =
        serde_json::from_slice(&bytes).map_err(|error| bad("scene.open", format!("{}: not a SoundCraft sketch: {error}", path.display())))?;
    sketch.validate(&path)?;
    engine.set_sketch(sketch, Some(path.clone()));
    Ok(status_value(engine))
}

fn save(engine: &mut Engine, params: &Value) -> Result<Value> {
    let Some(sketch) = engine.sketch.clone() else {
        return Err(bad("scene.save", "create or open a sketch first"));
    };
    let mut path = match str_param(params, "path").filter(|path| !path.trim().is_empty()) {
        Some(path) => PathBuf::from(path),
        None => engine.sketch_path.clone().map(PathBuf::from).ok_or_else(|| bad("scene.save", "choose a sketch path"))?,
    };
    if !path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case(EXTENSION)) {
        path.set_extension(EXTENSION);
    }
    let bytes = serde_json::to_vec_pretty(&sketch).map_err(|error| bad("scene.save", error.to_string()))?;
    let path_text = path.to_str().ok_or_else(|| bad("scene.save", "sketch path is not valid UTF-8"))?;
    io::write_file(path_text, &bytes)?;
    engine.sketch_path = Some(path.display().to_string());
    Ok(json!({"path":path,"bytes":bytes.len()}))
}

fn boundary_at(engine: &Engine, params: &Value) -> Result<Samples> {
    let Some(sketch) = &engine.sketch else {
        return Err(bad("scene.launch_cell", "create or open a sketch first"));
    };
    let requested = match params.get("at") {
        Some(value) => {
            Some(value.as_i64().filter(|at| *at >= 0).ok_or_else(|| bad("scene.launch_cell", "`at` must be a nonnegative sample position"))?)
        }
        None => None,
    };
    let position = requested.unwrap_or(engine.transport.position).max(0);
    let quantum = sketch.quantum_samples();
    let boundary = (position + quantum - 1) / quantum * quantum;
    Ok(boundary)
}

fn launch_cell(engine: &mut Engine, params: &Value) -> Result<Value> {
    const ID: &str = "scene.launch_cell";
    let at = boundary_at(engine, params)?;
    let Some(sketch) = engine.sketch.clone() else {
        return Err(bad(ID, "create or open a sketch first"));
    };
    let scene = index(params, "scene", ID, sketch.scenes.len())?;
    let track = index(params, "track", ID, sketch.tracks.len())?;
    let cell = sketch.cell(scene, track).ok_or_else(|| bad(ID, "that cell is empty"))?.clone();
    launch_snapshot(engine, Some(scene), vec![(scene, track)], vec![(0, track, at, cell)], at)?;
    let launch = engine.scene_launch.clone();
    Ok(json!({"at":at,"scene":scene,"track":track,"cells":[{"scene":scene,"track":track}],"launch":launch}))
}

fn populated_cells(sketch: &SceneSketch, scene: usize) -> Vec<(usize, usize)> {
    sketch.scenes[scene].cells.iter().enumerate().filter_map(|(track, cell)| cell.as_ref().map(|_| (scene, track))).collect()
}

fn launch_scene(engine: &mut Engine, params: &Value) -> Result<Value> {
    const ID: &str = "scene.launch_scene";
    let at = boundary_at(engine, params)?;
    let Some(sketch) = engine.sketch.clone() else {
        return Err(bad(ID, "create or open a sketch first"));
    };
    let scene = index(params, "scene", ID, sketch.scenes.len())?;
    let cells = populated_cells(&sketch, scene);
    if cells.is_empty() {
        return Err(bad(ID, "that scene has no populated cells"));
    }
    let placed = cells.iter().filter_map(|(_, track)| sketch.cell(scene, *track).map(|cell| (0, *track, at, cell.clone()))).collect();
    launch_snapshot(engine, Some(scene), cells.clone(), placed, at)?;
    let launch = engine.scene_launch.clone();
    Ok(json!({"at":at,"scene":scene,"cells":cells,"skipped":sketch.tracks.len().saturating_sub(cells.len()),"launch":launch}))
}

fn sequence_add(engine: &mut Engine, params: &Value) -> Result<Value> {
    const ID: &str = "scene.sequence_add";
    let Some(sketch) = engine.sketch.as_mut() else {
        return Err(bad(ID, "create or open a sketch first"));
    };
    let scene = index(params, "scene", ID, sketch.scenes.len())?;
    sketch.sequence.push(scene);
    Ok(json!({"sequence":sketch.sequence,"repeats":sketch.repeats}))
}

fn sequence_clear(engine: &mut Engine, _: &Value) -> Result<Value> {
    let Some(sketch) = engine.sketch.as_mut() else {
        return Err(bad("scene.sequence_clear", "create or open a sketch first"));
    };
    sketch.sequence.clear();
    Ok(json!({"sequence":[],"repeats":sketch.repeats}))
}

fn sequence_repeat(engine: &mut Engine, params: &Value) -> Result<Value> {
    const ID: &str = "scene.sequence_repeat";
    let Some(sketch) = engine.sketch.as_mut() else {
        return Err(bad(ID, "create or open a sketch first"));
    };
    let count = params.get("count").and_then(Value::as_u64).ok_or_else(|| bad(ID, "`count` is required"))?;
    sketch.repeats = u32::try_from(count).ok().filter(|count| (1..=128).contains(count)).ok_or_else(|| bad(ID, "repeat count must be 1 to 128"))?;
    Ok(json!({"sequence":sketch.sequence,"repeats":sketch.repeats}))
}

fn play_sequence(engine: &mut Engine, params: &Value) -> Result<Value> {
    const ID: &str = "scene.play_sequence";
    let at = boundary_at(engine, params)?;
    let Some(sketch) = engine.sketch.clone() else {
        return Err(bad(ID, "create or open a sketch first"));
    };
    if sketch.sequence.is_empty() {
        return Err(bad(ID, "add at least one scene to the sequence"));
    }
    let scene_span = sketch.bar_samples().saturating_mul(i64::from(sketch.scene_bars));
    let mut placed = Vec::new();
    let mut order = Vec::new();
    for pass in 0..sketch.repeats {
        for (step, scene) in sketch.sequence.iter().copied().enumerate() {
            let start = at.saturating_add(scene_span.saturating_mul(pass as i64 * sketch.sequence.len() as i64 + step as i64));
            order.push(scene);
            for track in 0..sketch.tracks.len() {
                if let Some(cell) = sketch.cell(scene, track) {
                    placed.push((step, track, start, cell.clone()));
                }
            }
        }
    }
    let length = scene_span.saturating_mul(sketch.sequence.len() as i64).saturating_mul(i64::from(sketch.repeats));
    launch_snapshot(engine, None, Vec::new(), placed, at)?;
    engine.scene_launch = Some(SceneLaunch {
        scene: None,
        cells: Vec::new(),
        at,
        sequence: Some(SequenceLaunch { order: order.clone(), repeats: sketch.repeats, length }),
    });
    Ok(json!({"at":at,"order":order,"repeats":sketch.repeats,"length":length,"launch":engine.scene_launch}))
}

/// Build a temporary playback session and hand it to the playback host. Cells may share a sketch
/// track; `placed` carries (sequence step, sketch track, absolute snapshot start, cell).
fn launch_snapshot(
    engine: &mut Engine,
    _scene: Option<usize>,
    cells: Vec<(usize, usize)>,
    placed: Vec<(usize, usize, Samples, SketchCell)>,
    at: Samples,
) -> Result<()> {
    let sketch = engine.sketch.as_ref().ok_or_else(|| bad("scene.launch", "create or open a sketch first"))?.clone();
    let rate = SampleRate::new(sketch.sample_rate).map_err(|_| bad("scene.launch", "invalid sketch sample rate"))?;
    let mut snapshot = soundcraft_model::Session::new(format!("{} Preview", sketch.name), rate);
    let _ = snapshot.tempo.set_tempo(0, sketch.tempo_bpm);
    let mut tracks = Vec::with_capacity(sketch.tracks.len());
    for name in &sketch.tracks {
        tracks.push(snapshot.add_track(TrackKind::Audio, ChannelFormat::Mono, Some(name)));
    }
    for (_, track, start, cell) in placed {
        let buffer = AudioBuffer { sample_rate: rate.hz(), channels: vec![cell.samples.clone()] };
        let source = io::add_source(&mut snapshot, &cell.name, buffer, None, FileFormat::Wav);
        let clip = Clip::audio(snapshot.new_clip_id(), cell.name, source, 0, start, cell.samples.len() as i64);
        edit::place_clip(&mut snapshot, tracks[track], clip);
    }
    let first = tracks.first().copied().unwrap_or(TrackId(0));
    engine.set_scene_preview(first, format!("{} Scene", sketch.name), snapshot);
    engine.transport_requests.push(TransportRequest::PlayFrom(at));
    engine.scene_launch = Some(SceneLaunch { scene: _scene, cells, at, sequence: None });
    Ok(())
}

fn place_cell(engine: &mut Engine, params: &Value) -> Result<Value> {
    const ID: &str = "scene.place_cell";
    let Some(sketch) = engine.sketch.clone() else {
        return Err(bad(ID, "create or open a sketch first"));
    };
    let scene = index(params, "scene", ID, sketch.scenes.len())?;
    let track = index(params, "track", ID, sketch.tracks.len())?;
    let cell = sketch.cell(scene, track).ok_or_else(|| bad(ID, "that cell is empty"))?.clone();
    let at = match params.get("at") {
        Some(value) => value.as_i64().filter(|at| *at >= 0).ok_or_else(|| bad(ID, "`at` must be a nonnegative sample position"))?,
        None => engine.session().edit.selection.start.max(0),
    };
    let requested = params.get("track_id").and_then(Value::as_u64).map(TrackId);
    let rate = engine.session().sample_rate;
    let target = requested.filter(|id| engine.session().track(*id).is_some_and(|track| track.kind == TrackKind::Audio)).or_else(|| {
        engine
            .session()
            .edit
            .selected_tracks
            .iter()
            .copied()
            .find(|id| engine.session().track(*id).is_some_and(|track| track.kind == TrackKind::Audio))
    });
    let mut resampled = cell.samples.clone();
    if sketch.sample_rate != rate.hz() {
        resampled = resample(&cell.samples, sketch.sample_rate, rate.hz());
    }
    let buffer = AudioBuffer { sample_rate: rate.hz(), channels: vec![resampled.clone()] };
    let name = cell.name.clone();
    let session = engine.session_mut();
    let target = target.unwrap_or_else(|| session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some(&name)));
    let source = io::add_source(session, &name, buffer, None, FileFormat::Wav);
    let clip_id = session.new_clip_id();
    let clip = Clip::audio(clip_id, name, source, 0, at, resampled.len() as i64);
    edit::place_clip(session, target, clip);
    session.edit.selection = soundcraft_time::Range::new(at, at.saturating_add(resampled.len() as i64));
    Ok(json!({"track":target,"clip":clip_id,"at":at,"length":resampled.len(),"scene":scene,"sketch_track":track}))
}

fn resample(samples: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || samples.is_empty() {
        return samples.to_vec();
    }
    let count = ((samples.len() as f64 * to as f64) / from as f64).round().max(1.0) as usize;
    (0..count)
        .map(|index| {
            let position = index as f64 * from as f64 / to as f64;
            let first = position.floor() as usize;
            let fraction = (position - first as f64) as f32;
            let a = samples.get(first).copied().unwrap_or(0.0);
            let b = samples.get(first + 1).copied().unwrap_or(a);
            a + (b - a) * fraction
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn scratch(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("soundcraft-scene-{}-{name}", std::process::id()))
    }

    #[test]
    fn a_sketch_round_trips_its_cells_and_sequence_in_its_own_file() {
        let path = scratch("roundtrip.scsketch");
        let _ = std::fs::remove_file(&path);
        let mut e = Engine::default();
        e.execute("scene.new", &json!({"name":"Ideas"})).unwrap();
        e.execute("scene.add_tone", &json!({"scene":0,"track":0,"seconds":0.2})).unwrap();
        e.execute("scene.sequence_add", &json!({"scene":0})).unwrap();
        e.execute("scene.sequence_repeat", &json!({"count":2})).unwrap();
        e.execute("scene.save", &json!({"path":path})).unwrap();
        assert!(path.exists());
        e.execute("scene.new", &json!({"name":"Other"})).unwrap();
        e.execute("scene.open", &json!({"path":path})).unwrap();
        let sketch = e.sketch.as_ref().unwrap();
        assert_eq!(sketch.name, "Ideas");
        assert!(sketch.cell(0, 0).is_some());
        assert_eq!(sketch.sequence, vec![0]);
        assert_eq!(sketch.repeats, 2);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn a_cell_launch_quantizes_without_changing_the_edit_timeline() {
        let mut e = Engine::default();
        e.execute("scene.new", &json!({"name":"Ideas"})).unwrap();
        e.execute("scene.add_tone", &json!({"scene":0,"track":0,"seconds":0.2})).unwrap();
        let before = e.session_arc();
        e.transport.position = 1;
        let result = e.execute("scene.launch_cell", &json!({"scene":0,"track":0})).unwrap();
        assert_eq!(result["at"], json!(e.sketch.as_ref().unwrap().quantum_samples()));
        assert_eq!(e.session(), before.as_ref());
        assert!(e.playlist_range_playback().is_some());
    }

    #[test]
    fn a_scene_launch_starts_populated_cells_together_and_skips_empty_tracks() {
        let mut e = Engine::default();
        e.execute("scene.new", &json!({"name":"Ideas"})).unwrap();
        for track in 0..2 {
            e.execute("scene.add_tone", &json!({"scene":0,"track":track,"seconds":0.2})).unwrap();
        }
        let result = e.execute("scene.launch_scene", &json!({"scene":0})).unwrap();
        assert_eq!(result["cells"].as_array().unwrap().len(), 2);
        assert_eq!(result["skipped"], 1);
        let preview = e.playlist_range_playback().unwrap();
        assert_eq!(preview.tracks.iter().filter(|track| track.kind == TrackKind::Audio).count(), 3);
        assert!(preview.tracks[2].clips().is_empty());
    }
}
