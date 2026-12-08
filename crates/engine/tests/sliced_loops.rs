//! Original WAVE fixtures. The audio and RIFF cue labels are generated here, not taken from a REX library.
use serde_json::{Value, json};
use soundcraft_engine::Engine;
use soundcraft_model::{FadeShape, SourceId, TrackId};
use soundcraft_time::Range;
use std::path::PathBuf;

#[path = "support/sliced_wave_fixture.rs"]
mod fixture;

const IMPORT: &str = "file.import_wave_slices";

struct Temp(PathBuf);
impl Temp {
    fn user_loop() -> Self {
        Self(soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "dex-wave-slices").unwrap())
    }

    fn wave(&self, stem: &str, rate: u32, labels: &[(u32, &str)], tempo: Option<f32>) -> PathBuf {
        let bytes = fixture::wave(rate, labels, tempo);
        let path = self.0.join(stem);
        std::fs::write(&path, bytes).unwrap();
        path
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn read_id(value: &Value) -> TrackId {
    serde_json::from_value(value["track"].clone()).unwrap()
}

fn spec(engine: &Engine, id: TrackId) -> Vec<(&str, i64, i64, i64)> {
    engine.session().track(id).unwrap().clips().iter().map(|c| (c.name.as_str(), c.source_offset(), c.start, c.length)).collect()
}

#[test]
fn wave_cues_make_editable_tempo_conformed_slices_and_configured_join_fades() {
    let folder = Temp::user_loop();
    // File order deliberately differs from source order. The final cue is an endpoint, not a clip.
    let path = folder.wave("Loop.wav", 48_000, &[(9632, "Hat"), (0, "Kick"), (32_000, "End"), (4800, "Snare")], Some(90.));
    let original = std::fs::read(&path).unwrap();
    let range = Range::new(600, 24_600);
    let mut faded = Engine::default();
    let with = faded.execute(IMPORT, &json!({"path":path,"at":600,"fade_ms":1.,"fade_shape":"equal_power"})).unwrap();
    assert_eq!(with["source_bpm"], 90.);
    assert_eq!(with["project_bpm"], 120.);
    assert_eq!(with["to"], range.end);
    let track = read_id(&with);
    let expected = vec![("Kick", 0, 600, 3600), ("Snare", 4800, 4200, 3624), ("Hat", 9632, 7824, 16_776)];
    assert_eq!(spec(&faded, track), expected);
    let clips = faded.session().track(track).unwrap().clips();
    let source: SourceId = serde_json::from_value(with["source"].clone()).unwrap();
    assert!(clips.iter().all(|c| c.source() == Some(source) && c.stretch == 1.0));
    assert_eq!(clips[0].fade_in.len, 0);
    assert_eq!(clips[1].fade_in.len, 48);
    assert_eq!(clips[1].fade_in.shape, FadeShape::EqualPower);
    assert_eq!(clips[2].fade_out.len, 0);
    assert_eq!(faded.session().pool.get(source).unwrap().buffer.channels[0][9632], 0.75);

    let audio = soundcraft_mix::render_clips(faded.session(), track, range);
    let half = std::f32::consts::FRAC_1_SQRT_2;
    assert!((audio[0][3600 - 24] - 0.25 * half).abs() < 1e-6);
    assert_eq!(audio[0][3600], 0.);
    assert!((audio[0][3600 + 24] + 0.5 * half).abs() < 1e-6);
    assert_eq!(audio[0][7224], 0.);
    assert_eq!(audio[0][7224 + 48], 0.75);

    let mut dry = Engine::default();
    let without = dry.execute(IMPORT, &json!({"path":path,"at":600,"fade_ms":0})).unwrap();
    let track_dry = read_id(&without);
    assert_eq!(spec(&dry, track_dry), expected);
    let dry_audio = soundcraft_mix::render_clips(dry.session(), track_dry, range);
    assert_eq!(&dry_audio[0][3599..3602], &[0.25, -0.5, -0.5]);
    assert_eq!(&dry_audio[0][7223..7226], &[-0.5, 0.75, 0.75]);
    assert_eq!(std::fs::read(&path).unwrap(), original);

    let saved = folder.0.join("SliceProject.scraft");
    faded.execute("session.save", &json!({"path":saved})).unwrap();
    let mut reopened = Engine::default();
    reopened.execute("session.open", &json!({"path":saved})).unwrap();
    assert_eq!(spec(&reopened, track), expected);
    assert_eq!(soundcraft_mix::render_clips(reopened.session(), track, range), audio);
    assert_eq!(std::fs::read(&path).unwrap(), original);
    dry.execute("edit.undo", &json!({})).unwrap();
    assert!(dry.session().tracks.is_empty() && dry.session().sources.is_empty());
}

#[test]
fn slice_rate_conversion_and_invalid_placements_are_atomic() {
    let temp = Temp::user_loop();
    let path = temp.wave("Rate.wav", 24_000, &[(2400, "Snare"), (4816, "Hat")], None);
    let mut engine = Engine::default();
    let created = engine.execute(IMPORT, &json!({"path":path,"at":100,"source_bpm":150.})).unwrap();
    let track = read_id(&created);
    assert_eq!(spec(&engine, track), vec![("Rate 1", 0, 100, 4800), ("Snare", 4800, 6100, 4832), ("Hat", 9632, 12_140, 4768)]);
    let wave = soundcraft_mix::render_clips(engine.session(), track, Range::new(4900, 6100));
    assert!(wave[0].iter().all(|&sample| sample == 0.));
    let before = engine.session_arc();
    assert!(engine.execute(IMPORT, &json!({"path":path, "track":track, "at":100})).is_err());
    let invalid = temp.wave("Invalid.wav", 48_000, &[(0, "Start"), (14_401, "Past end")], None);
    assert!(engine.execute(IMPORT, &json!({"path":invalid})).is_err());
    assert!(engine.execute(IMPORT, &json!({"path":path, "at":i64::MAX})).is_err());
    assert!(engine.execute(IMPORT, &json!({"path":path, "fade_ms":-1})).is_err());
    let fake = temp.0.join("not-a-wave.rx2");
    std::fs::write(&fake, b"CAT RE X2").unwrap(); // negative fixture only, not a claimed REX corpus file
    assert!(engine.execute(IMPORT, &json!({"path":fake})).is_err());
    let denied = soundcraft_engine::file_access::AutomationRoots::none();
    assert!(soundcraft_engine::file_access::confine(Some(&denied), || engine.execute(IMPORT, &json!({"path":path}))).is_err());
    assert!(std::sync::Arc::ptr_eq(&before, &engine.session_arc()));
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires the separately installed Chirashi converter"]
fn native_rex_slices_keep_their_authored_timing_and_playback_with_fades_on_or_off() {
    const REX: &str = "file.import_rex";
    let folder = Temp::user_loop();
    let rx2 = fixture::rex_fixture(&folder.0);
    let original = std::fs::read(&rx2).unwrap();
    let mut dry = Engine::default();
    let mut faded = Engine::default();
    let a = dry.execute(REX, &json!({"path":rx2,"at":600})).unwrap();
    let b = faded.execute(REX, &json!({"path":rx2,"at":600,"fade_ms":1,"fade_shape":"equal_power"})).unwrap();
    for result in [&a, &b] {
        assert_eq!(result["source_bpm"], 90.);
        assert_eq!(result["project_bpm"], 120.);
        assert_eq!(result["to"], 24_600);
    }
    let expected = vec![(0, 600, 3600), (4800, 4200, 3624), (9632, 7824, 16_776)];
    for (engine, result) in [(&dry, &a), (&faded, &b)] {
        assert_eq!(spec(engine, read_id(result)).into_iter().map(|(_, a, b, c)| (a, b, c)).collect::<Vec<_>>(), expected);
    }
    let range = Range::new(600, 24_600);
    let dry_pcm = soundcraft_mix::render_clips(dry.session(), read_id(&a), range);
    let fades_pcm = soundcraft_mix::render_clips(faded.session(), read_id(&b), range);
    let half = std::f32::consts::FRAC_1_SQRT_2;
    for (join, a, b) in [(3600, 0.25, -0.5), (7224, -0.5, 0.75)] {
        assert!((dry_pcm[0][join - 1] - a).abs() < 0.0001);
        assert!((dry_pcm[0][join] - b).abs() < 0.0001);
        assert!((fades_pcm[0][join - 24] - a * half).abs() < 0.0001);
        assert_eq!(fades_pcm[0][join], 0.);
        assert!((fades_pcm[0][join + 24] - b * half).abs() < 0.0001);
        assert_eq!(fades_pcm[0][join + 48], dry_pcm[0][join + 48]);
    }
    let saved = folder.0.join("REX Project.scraft");
    faded.execute("session.save_as", &json!({"path":saved})).unwrap();
    let mut reopened = Engine::default();
    reopened.execute("session.open", &json!({"path":saved})).unwrap();
    assert_eq!(soundcraft_mix::render_clips(reopened.session(), read_id(&b), range), fades_pcm);
    assert_eq!(std::fs::read(&rx2).unwrap(), original);

    let invalid = folder.0.join("invalid.rx2");
    std::fs::write(&invalid, b"not a native loop").unwrap();
    let previously = dry.session_arc();
    assert!(dry.execute(REX, &json!({"path": invalid})).is_err());
    assert!(std::sync::Arc::ptr_eq(&previously, &dry.session_arc()));
    let restricted = soundcraft_engine::file_access::AutomationRoots::none();
    let denied = soundcraft_engine::file_access::confine(Some(&restricted), || dry.execute(REX, &json!({"path": rx2})));
    assert!(denied.unwrap_err().to_string().contains("file-scoped automation"));
}
