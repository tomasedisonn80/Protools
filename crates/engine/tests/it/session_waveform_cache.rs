use craft_audio::{AudioBuffer, EncodeOptions, peaks::Peaks};
use serde_json::json;
use soundcraft_engine::{Engine, io::add_source};
use soundcraft_model::{FileFormat, SourceId};
use std::{
    fs,
    path::{Path, PathBuf},
};

struct Fixture(PathBuf);

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn reopen(project: &Path, source: SourceId, trace: &str, expected: &AudioBuffer) -> Vec<Peaks> {
    let mut engine = Engine::default();
    engine.execute("session.open", &json!({ "path": project })).unwrap();
    assert!(engine.messages.iter().any(|message| message == trace), "{:?}", engine.messages);
    let audio = engine.session().pool.get(source).expect("saved media plays");
    assert_eq!(audio.buffer.channels, expected.channels);
    assert_eq!(audio.peaks, expected.channels.iter().map(|samples| Peaks::build(samples)).collect::<Vec<_>>());
    audio.peaks.clone()
}

#[test]
fn managed_session_reuses_peaks_and_rebuilds_missing_or_stale_cache() {
    let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let fixture = Fixture(std::env::temp_dir().join(format!("soundcraft-session-peaks-{}-{nonce}", std::process::id())));
    fs::create_dir(&fixture.0).unwrap();
    let project = fixture.0.join("Peaks.scraft");
    let cache = fixture.0.join(".soundcraft-waveform-peaks");
    let mut engine = Engine::default();
    let sample_rate = engine.session().sample_rate.hz();
    let audio = AudioBuffer { sample_rate, channels: vec![(0..4096).map(|frame| (frame % 29 - 14) as f32 / 32.0).collect()] };
    let source = add_source(engine.session_mut(), "Generated spectrum", audio.clone(), None, FileFormat::Wav);
    engine.execute("session.save_as", &json!({ "path": project })).unwrap();
    let media = soundcraft_engine::io::audio_source_file(&engine, source).unwrap();
    assert!(media.starts_with(fixture.0.join("Audio Files")));
    assert!(!cache.exists());

    let generated = "Managed waveform peaks reused: 0, generated: 1.";
    let reused = "Managed waveform peaks reused: 1, generated: 0.";
    let original = reopen(&project, source, generated, &audio);
    assert_eq!(reopen(&project, source, reused, &audio), original);

    let slot =
        fs::read_dir(&cache).unwrap().map(|entry| entry.unwrap().path()).find(|path| path.extension().is_some_and(|ext| ext == "peaks")).unwrap();
    fs::write(&slot, b"truncated cache").unwrap();
    assert_eq!(reopen(&project, source, generated, &audio), original);
    assert_eq!(reopen(&project, source, reused, &audio), original);
    fs::remove_dir_all(&cache).unwrap();
    assert_eq!(reopen(&project, source, generated, &audio), original);

    let updated = AudioBuffer { sample_rate, channels: vec![vec![0.625; 4096]] };
    let bytes = craft_audio::encode(&updated, &EncodeOptions::default()).unwrap();
    fs::write(&media, bytes).unwrap();
    let changed = reopen(&project, source, generated, &updated);
    assert_ne!(changed, original);
    assert_eq!(reopen(&project, source, reused, &updated), changed);
}
