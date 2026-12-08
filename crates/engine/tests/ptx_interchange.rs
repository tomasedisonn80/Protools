#![cfg(target_os = "linux")]

use serde_json::{Value, json};
use soundcraft_engine::Engine;
use soundcraft_model::ClipContent;
use std::path::{Path, PathBuf};
use std::process::Command;

struct FixtureDir(PathBuf);

impl FixtureDir {
    fn new() -> Self {
        let mut nonce = [0; 16];
        getrandom::fill(&mut nonce).unwrap();
        let folder = std::env::temp_dir().join(format!("dex-ptx-test-{:032x}", u128::from_ne_bytes(nonce)));
        std::fs::create_dir(&folder).unwrap();
        Self(folder)
    }
}

impl Drop for FixtureDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn python(args: &[&Path]) -> Vec<u8> {
    let run = Command::new("python3").args(args).output().unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    run.stdout
}

#[test]
#[ignore = "requires the pinned, separately installed PTX toolkit documented in docs/codex-dex/ptx-interchange.md"]
fn native_ptx_opens_with_editable_tracks_media_and_mixer_and_exports_a_linked_copy() {
    let kit = PathBuf::from(std::env::var_os("SOUNDCRAFT_TEST_PTX_KIT").expect("set SOUNDCRAFT_TEST_PTX_KIT"));
    let tmp = FixtureDir::new();
    let root = &tmp.0;
    let wav = root.join("Synth Palm.wav");
    let generated = root.join("generate.py");
    std::fs::write(
        &generated,
        r#"import json, pathlib, struct, sys, wave
root = pathlib.Path(sys.argv[1]); wav = root / 'Synth Palm.wav'
with wave.open(str(wav), 'wb') as w:
    w.setparams((1, 2, 48000, 0, 'NONE', 'not compressed'))
    w.writeframes(b''.join(struct.pack('<h', 8192 if i % 120 < 60 else -8192) for i in range(48000)))
spec = {'rate': 48000, 'bits': 16, 'io': 1,
        'tracks': [{'name': 'Palm', 'kind': 'audio', 'stereo': False}],
        'clips': [{'track': 'Palm', 'wav': str(wav), 'name': 'Palm Cut', 'at': 7200, 'start': 1200, 'length': 9600}],
        'lanes': [{'track': 'Palm', 'lane': 'volume', 'points': '0:-60'},
                  {'track': 'Palm', 'lane': 'pan', 'points': '0:-25'}]}
(root / 'authored.json').write_text(json.dumps(spec))
"#,
    )
    .unwrap();
    python(&[&generated, root]);
    let source = root.join("Input/Original.ptx");
    python(&[&kit.join("tools/ptx_edit.py"), Path::new("buildspec"), &source, &root.join("authored.json")]);
    let source_bytes = std::fs::read(&source).unwrap();
    let wave_bytes = std::fs::read(wav).unwrap();
    let mut engine = Engine::default();
    let result = engine.execute("session.open", &json!({"path": source})).unwrap();
    assert_eq!(result["tracks"], 1);
    assert!(result["translation_report"].is_object());
    assert!(engine.path.is_none(), "normal save must not overwrite the PTX source");
    let track = &engine.session().tracks[0];
    assert_eq!(track.name, "Palm");
    assert!((track.mixer.volume_db + 6.0).abs() < 0.01);
    assert_eq!(track.mixer.pan, [-0.25]);
    let clip = &track.playlists[0].clips[0];
    assert_eq!((&*clip.name, clip.start, clip.length), ("Palm Cut", 7200, 9600));
    let ClipContent::Audio { source: audio, offset } = clip.content else { panic!("expected an editable audio clip") };
    assert_eq!(offset, 1200);
    assert_eq!(std::fs::read(soundcraft_engine::io::audio_source_file(&engine, audio).unwrap()).unwrap(), wave_bytes);

    let id = track.id;
    engine.execute("track.rename", &json!({"track": id, "name": "Edited Palm"})).unwrap();

    let exported = root.join("Exported/Destination.ptx");
    let report = engine.execute("file.export_ptx", &json!({"path": exported})).unwrap();
    assert!(report["translation_report"].is_object());
    let inspector = root.join("inspect.py");
    // The inspector uses -Infinity for inactive gains. Normalize those non-JSON
    // constants without changing the finite mixer fields that this test examines.
    std::fs::write(
        &inspector,
        r#"import json, subprocess, sys
raw = subprocess.check_output([sys.executable, *sys.argv[1:]])
print(json.dumps(json.loads(raw, parse_constant=lambda _: None)))
"#,
    )
    .unwrap();
    let decoded: Value = serde_json::from_slice(&python(&[&inspector, &kit.join("tools/ptx_decode.py"), &exported])).unwrap();
    assert_eq!(decoded["tracks"][0]["name"], "Edited Palm");
    assert_eq!(decoded["regions"][0]["start"], 1200);
    assert_eq!(decoded["regions"][0]["length"], 9600);
    assert_eq!(decoded["audio_placements"]["Edited Palm"][0]["samples"], 7200);
    assert_eq!(decoded["strips"][0]["volume_db"], -6.0);
    assert_eq!(decoded["strips"][0]["pan"][0][1], -25);
    assert_eq!(std::fs::read(root.join("Exported/Audio Files/Synth Palm.wav")).unwrap(), wave_bytes);
    assert_eq!(std::fs::read(&source).unwrap(), source_bytes);
    assert!(engine.path.is_none());
    assert!(engine.execute("file.export_ptx", &json!({"path": exported})).is_err());

    let broken = root.join("Invalid.ptx");
    std::fs::write(&broken, b"not a session").unwrap();
    assert!(engine.execute("session.open", &json!({"path": broken})).is_err());
    assert_eq!(engine.session().tracks[0].name, "Edited Palm");
    let roots = soundcraft_engine::file_access::AutomationRoots::new(&[root], &[root]).unwrap().unwrap();
    let blocked = soundcraft_engine::file_access::confine(Some(&roots), || engine.execute("session.open", &json!({"path": source})));
    assert!(blocked.unwrap_err().to_string().contains("file-scoped automation"));

    let saved = root.join("Saved/Editable.scraft");
    engine.execute("session.save_as", &json!({"path": saved})).unwrap();
    let mut reopened = Engine::default();
    let result = reopened.execute("session.open", &json!({"path": saved})).unwrap();
    assert_eq!(result["missing"], json!([]));
    assert_eq!(reopened.session().tracks[0].name, "Edited Palm");
}
