//! Native ARA editor and file round-trip on the real desktop command path.
#![cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))]

use craft_audio::AudioBuffer;
use serde_json::json;
use soundcraft_engine::{Engine, ara_clip};
use soundcraft_model::{ChannelFormat, Clip, FileFormat, Session, TrackKind};
use soundcraft_playback::Player;
use soundcraft_ui_egui::{Services, SoundApp};
use std::path::{Path, PathBuf};
use std::process::Command;

const PLUGIN: &str = "clap:org.soundcraft.fixture.ara";
const EDITOR: &str = "clip.ara_editor";

fn fixture(dir: &Path) -> PathBuf {
    let sdk = std::env::var_os("SOUNDCRAFT_TEST_ARA_API").expect("set SOUNDCRAFT_TEST_ARA_API to the ARA API header directory");
    let clap = std::env::var_os("SOUNDCRAFT_TEST_CLAP_HEADERS").expect("set SOUNDCRAFT_TEST_CLAP_HEADERS to the CLAP include directory");
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../clap-host/tests/ara_fixture");
    let path = dir.join("soundcraft-test-editor.clap");
    let mut cc = Command::new("c++");
    cc.args(["-std=c++17", "-Wall", "-Wextra", "-Werror", "-shared", "-fPIC", "-DTEST_X11_EDITOR", "-I"]).arg(sdk).arg("-I").arg(clap);
    if let Some(x11) = std::env::var_os("SOUNDCRAFT_TEST_X11_HEADERS") {
        cc.arg("-I").arg(x11);
    }
    assert!(cc.arg(source.join("editor.cpp")).args(["-Wl,-l:libX11.so.6", "-o"]).arg(&path).status().unwrap().success());
    let mut cc = Command::new("c++");
    cc.args(["-std=c++17", "-Wall", "-Wextra", "-Werror"]);
    if let Some(x11) = std::env::var_os("SOUNDCRAFT_TEST_X11_HEADERS") {
        cc.arg("-I").arg(x11);
    }
    let key = dir.join("fixture-gain-key");
    assert!(cc.arg(source.join("press_gain_key.cpp")).args(["-Wl,-l:libX11.so.6", "-o"]).arg(&key).status().unwrap().success());
    key
}

#[test]
#[ignore = "requires X11 and the published ARA/CLAP SDK headers; see docs/codex-dex/ara-editor.md"]
fn native_clip_editor_follows_trim_without_mutating_media_and_relinks_on_open() {
    // The native host also uses the application's named main thread for CLAP editor calls.
    std::thread::Builder::new().name("main".into()).spawn(exercise).unwrap().join().unwrap();
}

fn exercise() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("ara-editor-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let key = fixture(&dir);
    assert_eq!(soundcraft_clap_host::add_search_dir(&dir), 1);

    let mut session = Session::default();
    let rate = session.sample_rate.hz();
    assert_eq!(rate, 48_000);
    let pcm = AudioBuffer {
        sample_rate: rate,
        channels: vec![(0..8).map(|i| (i as f32 + 1.) / 16.).collect(), (0..8).map(|i| -(i as f32 + 1.) / 8.).collect()],
    };
    let source = soundcraft_engine::io::add_source(&mut session, "Original", pcm.clone(), None, FileFormat::Wav);
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Dialogue"));
    let clip = session.new_clip_id();
    session.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(Clip::audio(clip, "Dialogue clip", source, 1, 96_000, 4));
    let e = Engine::new(session);
    let (player, mut callback) = Player::callback_fixture(e.session_arc());
    let mut app = SoundApp::new(e, Some(player), Services::default());
    let ctx = egui::Context::default();
    let file = dir.join("ara.scraft");
    let save = json!({"path":file});
    app.run("session.save", save.clone()).unwrap();
    let source_file = dir.join("Audio Files").join("Original.wav");
    let original = std::fs::read(&source_file).unwrap();
    app.run("edit.select", json!({"clips":[clip],"tracks":[track]})).unwrap();
    assert!(app.run(EDITOR, json!({"plugin":"clap:unknown"})).is_err());
    let opened = app.run(EDITOR, json!({"plugin":PLUGIN})).unwrap();
    assert_eq!(opened["open"], true);
    assert_eq!(opened["clip"], json!(clip));
    assert_eq!(opened["placement"], json!({"source":source,"source_start":1,"timeline_start":96000,"length":4,"sample_rate":rate}));

    app.run(EDITOR, json!({"action":"capture"})).unwrap();
    let read = |app: &SoundApp| {
        let sample_archive = ara_clip::saved(app.engine.session(), clip).unwrap();
        let bytes = sample_archive.bytes().unwrap();
        let values: [f64; 8] = std::array::from_fn(|i| f64::from_ne_bytes(bytes[8 * i..8 * (i + 1)].try_into().unwrap()));
        let selected = i32::from_ne_bytes(bytes[64..68].try_into().unwrap());
        let edit = i32::from_ne_bytes(bytes[68..72].try_into().unwrap());
        (values, selected, edit)
    };
    let (values, selected, _) = read(&app);
    assert_eq!(&values[..7], &[1. / 48_000., 2., 4. / 48_000., 0.0625, -0.375, 0.5, -1.]);
    assert_eq!(selected, 1, "the plug-in's actual ARA editor view received the clip selection");

    app.run("edit.trim_clip", json!({"clip":clip,"start":96002})).unwrap();
    app.logic(&ctx);
    let state = app.run(EDITOR, json!({"action":"status"})).unwrap();
    assert_eq!(state["placement"], json!({"source":source,"source_start":3,"timeline_start":96002,"length":2,"sample_rate":rate}));
    let mut actual = [0.0; 8];
    let audition = app.run(EDITOR, json!({"action":"audition"})).unwrap();
    assert_eq!(audition["frames"], 2);
    callback(&mut actual);
    assert_eq!(&actual[..4], &[0.25, -0.5, 0.3125, -0.625]);

    assert!(Command::new(key).status().unwrap().success(), "send G to the actual editor window");
    app.logic(&ctx);
    assert_eq!(read(&app).0[7], 0.5, "the native model update marks the project with the editor change");
    assert!(app.engine.is_dirty());
    app.run(EDITOR, json!({"action":"audition"})).unwrap();
    callback(&mut actual);
    let edited = [0.125, -0.25, 0.15625, -0.3125];
    assert_eq!(&actual[..4], &edited);
    app.run("session.save", save.clone()).unwrap();
    let (values, selected, edit) = read(&app);
    assert_eq!(&values[..7], &[3. / 48_000., 96_002. / 48_000., 2. / 48_000., 0.0625, -0.375, 0.5, -1.]);
    assert_eq!((selected, edit), (1, 17));
    assert_eq!(values[7], 0.5);
    assert_eq!(app.engine.session().pool.get(source).unwrap().buffer, pcm);
    assert_eq!(std::fs::read(&source_file).unwrap(), original);

    // Reopen a real project in a fresh app. Availability does not imply automatic code loading.
    drop(app);
    let e = Engine::default();
    let (player, mut callback) = Player::callback_fixture(e.session_arc());
    let mut reopened = SoundApp::new(e, Some(player), Services::default());
    reopened.run("session.open", save).unwrap();
    assert_eq!(reopened.run(EDITOR, json!({"action":"status"})).unwrap()["open"], false);
    let placed = reopened.run(EDITOR, json!({"clip":clip})).unwrap();
    assert_eq!(placed["placement"], state["placement"]);
    reopened.run(EDITOR, json!({"action":"audition"})).unwrap();
    callback(&mut actual);
    assert_eq!(&actual[..4], &edited, "the restored ARA document must produce the same audible edit");
    reopened.run(EDITOR, json!({"action":"capture"})).unwrap();
    let (restored_values, _, restored_edit) = read(&reopened);
    assert_eq!((restored_values, restored_edit), (values, edit));
    assert_eq!(reopened.engine.session().find_clip(clip).unwrap().1.source(), Some(source));
    assert_eq!(reopened.engine.session().pool.get(source).unwrap().buffer, pcm);
    assert_eq!(std::fs::read(&source_file).unwrap(), original);
    drop(reopened);
    std::fs::remove_dir_all(&dir).unwrap();
}
