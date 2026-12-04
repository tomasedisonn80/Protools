use serde_json::{Value, json};
use soundcraft_engine::{Engine, edit::place_clip, io};
use soundcraft_model::{BitDepthSetting, ChannelFormat, Clip, ClipId, Fade, FadeShape, FileFormat, Session, TrackId, TrackKind};
use soundcraft_time::Range;

fn fixture(project: &str, extra_track: bool) -> (Engine, TrackId, ClipId) {
    let mut s = Session { name: project.into(), bit_depth: BitDepthSetting::Float32, ..Default::default() };
    if extra_track {
        s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Unrelated track"));
    }
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Preset target"));
    let hz = s.sample_rate.hz();
    let data = (0..28_000)
        .map(|frame| {
            let t = 2.0 * std::f32::consts::PI * frame as f32 / hz as f32;
            0.32 * (120.0 * t).sin() + 0.23 * (2800.0 * t).sin()
        })
        .collect();
    let audio = craft_audio::AudioBuffer { sample_rate: hz, channels: vec![data] };
    let source = io::add_source(&mut s, "Original preset signal", audio, None, FileFormat::Wav);
    let mut c = Clip::audio(s.new_clip_id(), "Fixed destination edit", source, 791, 1200, 21_000);
    c.fade_in = Fade { len: 182, shape: FadeShape::Linear, curvature: 0.4 };
    c.fade_out = Fade { len: 241, shape: FadeShape::SCurve, curvature: -0.3 };
    c.gain_db = -1.5;
    let id = c.id;
    place_clip(&mut s, track, c);
    s.edit.selected_tracks = vec![track];
    s.edit.selected_clips = vec![id];
    (Engine::new(s), track, id)
}

#[test]
fn named_clip_effects_preset_recalls_eq_and_dynamics_in_a_different_reopened_session() {
    let file = std::env::temp_dir().join(format!("soundcraft-clip-effects-{}.scfx", std::process::id()));
    let settings = json!({
        "eq.low_shelf_gain": -12.0, "eq.high_shelf_gain": 5.0, "comp.threshold": -18.0, "comp.ratio": 5.0, "gain": -3.0
    });
    let (mut author, _, _) = fixture("Preset author", false);
    author.execute("clip.effects_set", &json!({"params": settings, "dynamics": "compressor"})).unwrap();
    let saved_state = author.session_arc();
    let descriptor = author.execute("clip.save_effects_preset", &json!({"path": file, "name": "Low Cut and Compression"})).unwrap();
    assert_eq!(descriptor["name"], "Low Cut and Compression");
    assert_eq!(author.session(), saved_state.as_ref());
    assert!(author.execute("clip.save_effects_preset", &json!({"path": file, "name": "Must not overwrite"})).is_err());
    let saved: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(saved["name"], "Low Cut and Compression");
    assert_eq!(saved["params"]["comp.threshold"], -18.0);

    let (mut target, track, id) = fixture("Different destination", true);
    target.execute("clip.effects_set", &json!({"params": {"eq.low_shelf_gain": 11.0, "eq.mid1_gain": 7.0}, "dynamics": "gate"})).unwrap();
    let (session, _) = io::session_bundle(target.session()).unwrap();
    let mut reopened = Engine::default();
    io::open_session_bytes(&mut reopened, "Different destination reopened", &session).unwrap();
    let dry_state = reopened.session_arc();
    let before = dry_state.find_clip(id).unwrap().1;
    let range = Range::new(before.start, before.end());
    let dry = soundcraft_mix::render_range(&dry_state, range, 256);
    let recalled = reopened.execute("clip.recall_effects_preset", &json!({"path": file})).unwrap();
    assert_eq!(recalled["name"], "Low Cut and Compression");
    let wet = reopened.session_arc();
    let status = soundcraft_mix::clip_effects_status(&wet, id);
    assert!(status.eq && status.dynamics && status.gain);
    assert!(!wet.edit.values.contains_key(&format!("clip_fx.{}.eq.mid1_gain", id.0)));
    assert_eq!(wet.find_clip(id), dry_state.find_clip(id));
    assert_eq!(wet.sources, dry_state.sources);
    assert!(!soundcraft_mix::render_clips(&wet, track, range)[0].iter().all(|sample| *sample == 0.0));
    assert_ne!(soundcraft_mix::render_range(&wet, range, 256), dry);
    let (mut reference, _, _) = fixture("Independently configured", true);
    reference.execute("clip.effects_set", &json!({"params": settings, "dynamics": "compressor"})).unwrap();
    assert!(soundcraft_mix::render_range(reference.session(), range, 256) == soundcraft_mix::render_range(&wet, range, 256));

    assert!(reopened.undo());
    assert_eq!(reopened.session(), dry_state.as_ref());
    std::fs::write(&file, br#"{"format":"unrelated","version":1,"name":"Broken","params":{},"bypassed":false}"#).unwrap();
    assert!(reopened.execute("clip.recall_effects_preset", &json!({"path": file})).is_err());
    assert_eq!(reopened.session(), dry_state.as_ref());
    std::fs::remove_file(file).unwrap();
}
