use super::{CommandSpec, bad, drum_samples::drum_track, has_selection, str_param};
use crate::{Engine, EngineError, Result, cmd};
use serde_json::{Value, json};
use soundcraft_midi::{Note, Sequence, Smf, SmfTrack};
use soundcraft_model::drum_pattern::{MAX_EXPORT_BARS, strikes};

const ID: &str = "file.export_drum_pattern";
const AUDIO: &str = "file.export_drum_pattern_audio";
const MAX_NOTES: usize = 262_144;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            noundo "file.export_drum_pattern",
            "Export Drum Pattern MIDI",
            [],
            None,
            "{track?, path, bars?}: write the drum step pattern from bar 1 (default one bar)",
            has_selection,
            run
        ),
        cmd!(
            noundo "file.export_drum_pattern_audio",
            "Export Drum Pattern Lane Audio",
            [],
            None,
            "{track?, dir, bars?}: stream a time-aligned WAV from each programmed lane (default one bar)",
            has_selection,
            run_audio
        ),
    ]
}

fn run(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = drum_track(e, ID, p)?;
    let path = str_param(p, "path").filter(|path| !path.is_empty()).ok_or_else(|| bad(ID, "Choose a MIDI file path."))?;
    let bars = export_bars(p, ID)?;
    let session = e.session();
    let (track, insert) = session
        .track(id)
        .and_then(|track| track.instrument.as_ref().map(|insert| (track, insert)))
        .ok_or_else(|| bad(ID, "Choose a Drum Synth instrument track."))?;
    let end_tick = session.tempo.bar_start_tick(bars + 1);
    let mut sequence = Sequence::default();
    for hit in strikes(insert, 0.0..end_tick as f64) {
        if sequence.notes.len() == MAX_NOTES {
            return Err(bad(ID, "The pattern has too many notes for one export."));
        }
        sequence.notes.push(Note {
            pitch: hit.note,
            velocity: hit.velocity,
            release_velocity: 64,
            muted: false,
            channel: 9,
            start: hit.tick,
            length: hit.gate_ticks.min(end_tick - hit.tick).max(1),
        });
    }
    sequence.sort();
    let notes = sequence.notes.len();
    let smf = Smf {
        format: 0,
        tracks: vec![SmfTrack { name: track.name.clone(), sequence }],
        tempos: session.tempo.tempos().iter().take_while(|t| t.tick < end_tick).map(|t| (t.tick, t.bpm)).collect(),
        meters: session
            .tempo
            .meters()
            .iter()
            .take_while(|m| m.tick < end_tick)
            .map(|m| (m.tick, u8::try_from(m.numerator).unwrap_or(4), u8::try_from(m.denominator).unwrap_or(4)))
            .collect(),
        // The writer ends the track at its last event. Keep the selected span even if its tail is silent.
        markers: vec![(end_tick, "End of Pattern".into())],
        key_sigs: Vec::new(),
    };
    let bytes = soundcraft_midi::write_smf(&smf).map_err(|err| EngineError::Io(err.to_string()))?;
    crate::io::write_file(path, &bytes)?;
    Ok(json!({"track":id,"path":path,"notes":notes,"end_tick":end_tick}))
}

fn run_audio(e: &mut Engine, p: &Value) -> Result<Value> {
    let track = drum_track(e, AUDIO, p)?;
    let directory = str_param(p, "dir").filter(|dir| !dir.is_empty()).ok_or_else(|| bad(AUDIO, "Choose a folder for lane audio."))?;
    let bars = export_bars(p, AUDIO)?;
    let session = e.session();
    let frames = session.tempo.tick_to_samples(session.tempo.bar_start_tick(bars + 1), session.sample_rate);
    let files = crate::io::drum_pattern::bounce_lanes(session, track, directory, soundcraft_time::Range::new(0, frames))?;
    let files: Vec<_> = files.into_iter().map(|(note, path)| json!({"note":note,"path":path})).collect();
    Ok(json!({"track":track,"start":0,"frames":frames,"sample_rate":session.sample_rate.hz(),"files":files}))
}

fn export_bars(p: &Value, command: &str) -> Result<i64> {
    let Some(value) = p.get("bars") else { return Ok(1) };
    value
        .as_i64()
        .filter(|count| (1..=i64::from(MAX_EXPORT_BARS)).contains(count))
        .ok_or_else(|| bad(command, "Export length must be between 1 and 64 bars."))
}
