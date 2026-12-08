use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_model::surround_automation::SurroundLane;
use std::path::{Path, PathBuf};
use std::process::Command;

#[path = "support/adm_programme_fixture.rs"]
mod fixture;

struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        Self(soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "dex-adm-programmes").unwrap())
    }

    fn master(&self) -> PathBuf {
        self.0.join("Dialogue.bw64")
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn adm_language_programmes_round_trip_the_shared_bed_and_isolated_dialogue() {
    let dir = Temp::new();
    let path = dir.master();
    let (mut engine, plan) = fixture::plan(&path);
    let original = engine.session_arc();
    let report = engine.execute("file.export_adm_presentations", &plan).unwrap();
    assert!(std::sync::Arc::ptr_eq(&engine.session_arc(), &original));
    assert_eq!(report["channels"], 4);
    assert_eq!(report["beds"], 1);
    assert_eq!(report["objects"], 2);
    assert_eq!(report["programmes"][0]["id"], "APR_1001");
    assert_eq!(report["programmes"][1]["language"], "fra");
    let bytes = std::fs::read(&path).unwrap();
    let (info, pcm) = craft_audio::decode(&bytes, Some("wav")).unwrap();
    assert_eq!((info.channels, info.frames, info.sample_rate), (4, fixture::FRAMES, fixture::RATE));
    for (channel, samples) in pcm.channels.iter().enumerate() {
        for (sample, actual) in samples.iter().enumerate() {
            assert!((actual - fixture::tone(fixture::START as usize + sample, channel)).abs() < 2e-6);
        }
    }

    let preview = engine.execute("file.preview_adm", &json!({"path":path})).unwrap();
    assert_eq!(
        preview["programmes"],
        json!([
            {"id":"APR_1001","name":"English","language":"eng","objects":["AO_1001","AO_1002"]},
            {"id":"APR_1002","name":"French","language":"fra","objects":["AO_1001","AO_1003"]}
        ])
    );
    assert!(engine.execute("file.import_adm", &json!({"path":path})).unwrap_err().to_string().contains("Choose an ADM programme"));
    assert!(engine.execute("file.import_adm", &json!({"path":path,"programme":"APR_DEAD"})).is_err());
    assert!(std::sync::Arc::ptr_eq(&engine.session_arc(), &original));
    let bad = dir.0.join("Invalid.bw64");
    let mut invalid = plan.clone();
    invalid["path"] = json!(bad);
    invalid["dialogue"][1]["track"] = invalid["dialogue"][0]["track"].clone();
    assert!(engine.execute("file.export_adm_presentations", &invalid).is_err());
    assert!(!bad.exists());

    let wrong_extension = dir.0.join("NotAnMpegHStream.mhm");
    let mut misleading = plan.clone();
    misleading["path"] = json!(wrong_extension);
    assert!(engine.execute("file.export_adm_presentations", &misleading).is_err());
    assert!(!wrong_extension.exists());

    let broken = dir.0.join("BrokenReference.bw64");
    let mut malformed = bytes.clone();
    let key = b">ACO_1002</audioContentIDRef>";
    let point = malformed.windows(key.len()).position(|data| data == key).unwrap();
    malformed[point + 1..point + 9].copy_from_slice(b"ACO_FFFF");
    std::fs::write(&broken, malformed).unwrap();
    let error = engine.execute("file.import_adm", &json!({"path":broken,"programme":"APR_1001"})).unwrap_err();
    assert!(error.to_string().contains("unresolved ADM programme content"));
    assert!(std::sync::Arc::ptr_eq(&engine.session_arc(), &original));

    let mut selected_programme_audio = Vec::new();
    for (programme, name, expected_channel) in [("APR_1001", "English Dialogue", 2), ("APR_1002", "French Dialogue", 3)] {
        let mut imported = Engine::default();
        let result = imported.execute("file.import_adm", &json!({"path":path,"programme":programme,"use_timestamp":true})).unwrap();
        assert_eq!(result["programme"], programme);
        let session = imported.session();
        assert_eq!(session.tracks.iter().map(|track| track.name.as_str()).collect::<Vec<_>>(), ["Shared Atmosphere", name]);
        let buffer = |track: usize| &session.pool.get(session.tracks[track].clips()[0].source().unwrap()).unwrap().buffer.channels;
        assert_eq!(buffer(0), &pcm.channels[0..2]);
        assert_eq!(buffer(1), &pcm.channels[expected_channel..expected_channel + 1]);
        let track = &session.tracks[1];
        let at = 96_000 + fixture::START;
        assert_eq!(track.clips()[0].start, at);
        if programme == "APR_1001" {
            let lane = track.lane(&soundcraft_model::AutoParam::parse(SurroundLane::LeftRight.id()).unwrap()).unwrap();
            assert!((lane.value_at(at, 0.) + 0.25).abs() < 1e-5);
            assert!((lane.value_at(at + fixture::FRAMES as i64 / 2, 0.) - 0.25).abs() < 1e-5);
        }
        selected_programme_audio.push(buffer(0).clone());
    }
    assert_eq!(selected_programme_audio[0], selected_programme_audio[1]);
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
}

fn component(samples: &[f32], frequency: u32) -> f64 {
    let phase = std::f64::consts::TAU * f64::from(frequency) / f64::from(fixture::RATE);
    let mut real = 0.;
    let mut imag = 0.;
    for (index, &sample) in samples.iter().enumerate() {
        real += f64::from(sample) * (phase * index as f64).cos();
        imag += f64::from(sample) * (phase * index as f64).sin();
    }
    2. * real.hypot(imag) / samples.len() as f64
}

fn render(renderer: &Path, master: &Path, path: &Path, programme: &str) -> Vec<Vec<f32>> {
    let output = Command::new(renderer).args(["--strict", "--programme", programme, "-s", "0+2+0"]).arg(master).arg(path).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let data = std::fs::read(path).unwrap();
    let (info, pcm) = craft_audio::decode(&data, Some("wav")).unwrap();
    assert_eq!((info.channels, info.frames, info.sample_rate), (2, fixture::FRAMES, fixture::RATE));
    pcm.channels
}

#[test]
#[ignore = "requires the independent EBU ADM Renderer executable; see docs/codex-dex/adm-language-programmes.md"]
fn independent_adm_renderer_selects_one_language_and_preserves_the_bed() {
    let renderer = PathBuf::from(std::env::var_os("SOUNDCRAFT_TEST_EAR_RENDER").expect("provide the path to ear-render"));
    let dir = Temp::new();
    let master = dir.master();
    let (mut engine, plan) = fixture::plan(&master);
    engine.execute("file.export_adm_presentations", &plan).unwrap();

    let left = render(&renderer, &master, &dir.0.join("English.bw64"), "APR_1001");
    let right = render(&renderer, &master, &dir.0.join("French.bw64"), "APR_1002");
    for (program, expected, absent) in [(&left, 710, 910), (&right, 910, 710)] {
        assert!((component(&program[0], 310) - 0.1).abs() < 1e-4);
        assert!((component(&program[1], 510) - 0.15).abs() < 1e-4);
        let energy = |freq| program.iter().map(|channel| component(channel, freq)).sum::<f64>();
        assert!(energy(expected) > 0.08, "selected dialogue did not render");
        assert!(energy(absent) < 1e-3, "unselected dialogue leaked into the programme");
    }
}
