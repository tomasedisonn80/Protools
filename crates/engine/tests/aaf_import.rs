use craft_audio::{AudioBuffer, BitDepth, EncodeOptions};
use serde_json::{Value, json};
use soundcraft_engine::{Engine, file_access};
use soundcraft_model::{ChannelFormat, Session, TrackKind};
use soundcraft_time::SampleRate;
use std::{
    io::{Cursor, Read},
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

struct Fixture {
    dir: PathBuf,
    params: Value,
}
impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!("soundcraft-aaf-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("Source á with spaces.wav");
        let mut ch = vec![0.0; 480000];
        ch[96000] = 0.5;
        let bytes = craft_audio::encode(
            &AudioBuffer { sample_rate: 48000, channels: vec![ch] },
            &EncodeOptions::new(craft_audio::EncodeFormat::Wav).with_bit_depth(BitDepth::Int16),
        )
        .unwrap();
        std::fs::write(&path, bytes).unwrap();
        let params = json!({"plan":{"schema_version":1,"name":"AAF test","sample_rate":48000,"timecode_start":[3600,1],"frame_rate":{"rate":[25,1],"drop":false},"warnings":["Test warning"],
            "sources":[{"key":"source","name":"Original source","path":std::fs::canonicalize(&path).unwrap(),"channels":1,"frames":480000,"sample_rate":48000}],
            "tracks":[{"name":"DX","channels":1,"clips":[{"name":"Cut","source":"source","start":[1,1],"end":[3,1],"offset":[2,1]}]},
                      {"name":"Empty","channels":1,"clips":[]}]},"media_dir":dir,"selected":[0],"mapping":"absolute","media":"copy","offset_samples":0});
        Self { dir, params }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}
fn existing() -> Engine {
    let mut s = Session::new("Existing", SampleRate::HZ_48000);
    s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Keep"));
    Engine::new(s)
}
#[test]
fn absolute_mapping_preserves_source_window_and_is_one_undo_step() {
    let f = Fixture::new();
    let mut e = existing();
    let before = e.session().to_json().unwrap();
    let report = e.execute("file.import_aaf", &f.params).unwrap();
    assert_eq!(report["tracks"].as_array().unwrap().len(), 1);
    assert_eq!(e.session().tracks.len(), 2);
    let c = &e.session().tracks[1].clips()[0];
    assert_eq!((c.start, c.length, c.source_offset()), (172848000, 96000, 96000));
    assert_eq!(e.session().sources[0].frames, 480000);
    assert!(e.session().sources[0].unsaved);
    let source = c.source().unwrap();
    assert_eq!(e.session().pool.get(source).unwrap().channel(0).unwrap()[96000], 0.5);
    assert_eq!(e.undo_label(), Some("Session Data (AAF)..."));
    e.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(e.session().to_json().unwrap(), before);
}
#[test]
fn relative_mapping_and_track_selection_do_not_replace_existing_tracks() {
    let mut f = Fixture::new();
    let mut e = existing();
    f.params["mapping"] = json!("relative");
    f.params["offset_samples"] = json!(96000);
    e.execute("file.import_aaf", &f.params).unwrap();
    assert_eq!(e.session().tracks[0].name, "Keep");
    assert_eq!(e.session().tracks[1].name, "DX");
    assert_eq!(e.session().tracks[1].clips()[0].start, 144000);
    assert!(e.session().sources[0].unsaved);
}
#[test]
fn empty_session_adopts_source_clock_and_save_collects_the_whole_source() {
    let f = Fixture::new();
    let mut e = Engine::default();
    e.execute("file.import_aaf", &f.params).unwrap();
    assert_eq!(e.session().timecode_start, 172800000);
    assert_eq!(e.session().tracks[0].clips()[0].start, 48000);
    let dest = f.dir.join("Saved/session.scraft");
    soundcraft_engine::io::save_session(&mut e, &dest.to_string_lossy()).unwrap();
    let file = f.dir.join("Saved").join(&e.session().sources[0].path);
    let info = craft_audio::probe(&std::fs::read(file).unwrap(), Some("wav")).unwrap();
    assert_eq!(info.frames, 480000);
    assert_eq!(e.session().tracks[0].clips()[0].source_offset(), 96000);
}
#[test]
fn invalid_inputs_fail_without_mutation() {
    let f = Fixture::new();
    let mut e = existing();
    let before = e.session().to_json().unwrap();
    for update in [
        json!({"selected":[]}),
        json!({"selected":[99]}),
        json!({"selected":[0,0]}),
        json!({"mapping":"unknown"}),
        json!({"media":"link"}),
        json!({"offset_samples":-172900000}),
    ] {
        let mut p = f.params.clone();
        for (k, v) in update.as_object().unwrap() {
            p[k] = v.clone();
        }
        assert!(e.execute("file.import_aaf", &p).is_err());
        assert_eq!(e.session().to_json().unwrap(), before);
        assert!(e.undo_label().is_none());
    }
    std::fs::remove_file(f.dir.join("Source á with spaces.wav")).unwrap();
    assert!(e.execute("file.import_aaf", &f.params).is_err());
    assert_eq!(e.session().to_json().unwrap(), before);
}
#[test]
fn aaf_converts_audio_to_an_existing_session_rate_and_keeps_media_confined() {
    let f = Fixture::new();
    let mut s = Session::new("44.1", SampleRate::HZ_44100);
    s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Existing"));
    let mut e = Engine::new(s);
    e.execute("file.import_aaf", &f.params).unwrap();
    let clip = &e.session().tracks[1].clips()[0];
    assert_eq!((clip.start, clip.length, clip.source_offset()), (158_804_100, 88_200, 88_200));
    assert_eq!(e.session().sample_rate, SampleRate::HZ_44100);
    assert_eq!(e.session().sources[0].frames, 441_000);
    let restricted = f.dir.join("allowed");
    std::fs::create_dir(&restricted).unwrap();
    let roots = file_access::AutomationRoots::new(&[restricted.as_path()], &[]).unwrap();
    let mut e = existing();
    assert!(file_access::confine(roots.as_ref(), || e.execute("file.import_aaf", &f.params)).is_err());
    assert_eq!(e.session().tracks.len(), 1);
}

#[test]
fn mixed_rate_aaf_media_preserves_edit_positions_offsets_and_pitch() {
    let mut fixture = Fixture::new();
    let path = fixture.dir.join("Tone 44.1k.wav");
    let tone = |sample: usize, rate: f32| (sample as f32 * 440.0 * std::f32::consts::TAU / rate).sin() * 0.5;
    let audio = AudioBuffer { sample_rate: 44_100, channels: vec![(0..44_100).map(|sample| tone(sample, 44_100.0)).collect()] };
    let bytes = craft_audio::encode(&audio, &EncodeOptions::new(craft_audio::EncodeFormat::Wav).with_bit_depth(BitDepth::Int16)).unwrap();
    std::fs::write(&path, bytes).unwrap();
    fixture.params["plan"]["sources"].as_array_mut().unwrap().push(json!({
        "key":"tone", "name":"Tone", "path":std::fs::canonicalize(path).unwrap(), "channels":1, "frames":44100, "sample_rate":44100
    }));
    fixture.params["plan"]["tracks"][1] = json!({"name":"Tone track", "channels":1, "clips":[{
        "name":"Tone edit", "source":"tone", "start":[1,4], "end":[3,4], "offset":[1,10]
    }]});
    fixture.params["selected"] = json!([0, 1]);
    fixture.params["mapping"] = json!("relative");
    let mut engine = existing();
    engine.execute("file.import_aaf", &fixture.params).unwrap();
    let session = engine.session();
    let unchanged = &session.tracks[1].clips()[0];
    assert_eq!((unchanged.start, unchanged.length, unchanged.source_offset()), (48_000, 96_000, 96_000));
    let clip = &session.tracks[2].clips()[0];
    assert_eq!((clip.start, clip.length, clip.source_offset()), (12_000, 24_000, 4_800));
    let source_id = clip.source().unwrap();
    let source = session.source(source_id).unwrap();
    assert_eq!((source.sample_rate, source.frames), (48_000, 48_000));
    let converted = session.pool.get(source_id).unwrap().channel(0).unwrap();
    for (index, sample) in converted.iter().enumerate().skip(4_800).take(512) {
        assert!((sample - tone(index, 48_000.0)).abs() < 0.02, "sample {index}: {sample}");
    }
}
#[test]
fn import_confines_the_plans_media_to_the_media_folder_again() {
    // A plan is caller-supplied (MCP, automation): editing its paths must not reach other files.
    let f = Fixture::new();
    let mut e = existing();
    let before = e.session().to_json().unwrap();
    let elsewhere = f.dir.join("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    std::fs::copy(f.dir.join("Source á with spaces.wav"), elsewhere.join("Source á with spaces.wav")).unwrap();
    let outside = std::fs::canonicalize(elsewhere.join("Source á with spaces.wav")).unwrap();
    let traversal = elsewhere.join("..").join("elsewhere").join("Source á with spaces.wav");
    for path in [json!(outside), json!(traversal)] {
        let mut p = f.params.clone();
        p["plan"]["sources"][0]["path"] = path.clone();
        let err = e.execute("file.import_aaf", &p).unwrap_err().to_string();
        assert!(err.contains("outside the media folder"), "{path}: {err}");
    }
    #[cfg(unix)]
    {
        let link = f.dir.join("link.wav");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        let mut p = f.params.clone();
        p["plan"]["sources"][0]["path"] = json!(link);
        assert!(e.execute("file.import_aaf", &p).unwrap_err().to_string().contains("outside the media folder"));
    }
    let mut p = f.params.clone();
    p.as_object_mut().unwrap().remove("media_dir");
    assert!(e.execute("file.import_aaf", &p).unwrap_err().to_string().contains("media_dir"));
    assert_eq!(e.session().to_json().unwrap(), before);
    assert!(e.undo_label().is_none());
}
#[test]
fn playing_import_cannot_bypass_the_transport_guard_with_target_params() {
    let f = Fixture::new();
    let mut e = existing();
    e.transport.playing = true;
    let mut p = f.params.clone();
    p["tracks"] = json!([1]);
    assert!(e.execute("file.import_aaf", &p).is_err());
    assert_eq!(e.session().tracks.len(), 1);
}

/// A synthetic AAF (two tracks, three edits, chained source offsets) written by pyaaf2. Its
/// external WAVs are regenerated here with the same names, layouts and lengths.
struct AafFolder {
    dir: PathBuf,
}
impl AafFolder {
    fn new() -> Self {
        let dir = Fixture::new().dir.with_extension("aaf");
        std::fs::create_dir(&dir).unwrap();
        std::fs::copy(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/synthetic-two-tracks.aaf"), dir.join("Montaje sintético.aaf")).unwrap();
        for (name, channels) in [("Diálogo á #1.wav", 1), ("Ambiente estéreo.wav", 2)] {
            let audio = AudioBuffer { sample_rate: 48000, channels: vec![vec![0.25; 384000]; channels] };
            let options = EncodeOptions::new(craft_audio::EncodeFormat::Wav).with_bit_depth(BitDepth::Int16);
            std::fs::write(dir.join(name), craft_audio::encode(&audio, &options).unwrap()).unwrap();
        }
        Self { dir }
    }
    fn preview(&self) -> soundcraft_engine::Result<Value> {
        let aaf = self.dir.join("Montaje sintético.aaf");
        Engine::default().execute("file.preview_aaf", &json!({"path": aaf, "media_dir": self.dir}))
    }
}
impl Drop for AafFolder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn rust_reader_turns_an_aaf_file_into_editable_tracks() {
    let f = AafFolder::new();
    let preview = f.preview().unwrap();
    let plan = &preview["plan"];
    assert_eq!(plan["name"], "Clase AAF — cortes y handles");
    assert_eq!(plan["timecode_start"], json!([3600, 1]));
    assert_eq!(plan["frame_rate"], json!({"rate": [25, 1], "drop": false}));
    let names: Vec<_> = plan["tracks"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["01 Diálogo", "02 Ambiente estéreo"]);
    assert_eq!(plan["tracks"][0]["clips"][1]["offset"], json!([7, 2]));
    let channels: Vec<_> = plan["sources"].as_array().unwrap().iter().map(|s| s["channels"].as_u64().unwrap()).collect();
    assert_eq!(channels, [1, 2]);
    assert!(plan["sources"][0]["path"].as_str().unwrap().ends_with("Diálogo á #1.wav"));

    let mut e = Engine::default();
    e.execute("file.import_aaf", &json!({"plan": plan, "media_dir": f.dir, "selected": [0, 1]})).unwrap();
    let edits: Vec<_> = e.session().tracks.iter().flat_map(|t| t.clips()).map(|c| (c.start, c.length, c.source_offset())).collect();
    assert_eq!(edits, [(48000, 96000, 48000), (192000, 48000, 168000), (0, 240000, 72000)]);
    assert_eq!(e.session().timecode_start, 3600 * 48000);
    assert_eq!(e.session().tracks[1].channels(), 2);
}

#[test]
fn rust_reader_imports_mixed_rate_aaf_and_saves_converted_media() {
    let fixture = AafFolder::new();
    let aaf = fixture.dir.join("Montaje sintético.aaf");
    let mut content = std::fs::read(&aaf).unwrap();
    // This variant changes the ambience file slot and WAV descriptor rate, both durations,
    // and the master clip's source start so it still points to the same time after conversion.
    for (offset, before, after) in [
        (0x6f430, [0x80, 0xbb], [0x44, 0xac]),
        (0x6f4b7, [0x00, 0xdc], [0x20, 0x62]),
        (0x6f522, [0x80, 0xbb], [0x44, 0xac]),
        (0x6f52a, [0x00, 0xdc], [0x20, 0x62]),
        (0x6f83f, [0xc0, 0x5d], [0x22, 0x56]),
    ] {
        assert_eq!(&content[offset..offset + 2], before);
        content[offset..offset + 2].copy_from_slice(&after);
    }
    std::fs::write(aaf, content).unwrap();
    let tone = AudioBuffer { sample_rate: 44_100, channels: vec![vec![0.25; 352_800], vec![-0.5; 352_800]] };
    let options = EncodeOptions::new(craft_audio::EncodeFormat::Wav).with_bit_depth(BitDepth::Int16);
    std::fs::write(fixture.dir.join("Ambiente estéreo.wav"), craft_audio::encode(&tone, &options).unwrap()).unwrap();

    let preview = fixture.preview().unwrap();
    assert_eq!(preview["sample_rate"], 48_000);
    assert_eq!(preview["plan"]["sources"][1]["sample_rate"], 44_100);
    let warnings = preview["warnings"].as_array().unwrap();
    assert!(warnings.iter().any(|warning| warning.as_str().is_some_and(|text| text.contains("Mixed audio sample rates"))));
    let mut engine = Engine::default();
    engine.execute("file.import_aaf", &json!({"plan": preview["plan"], "media_dir": fixture.dir, "selected": [0, 1]})).unwrap();
    let clip = &engine.session().tracks[1].clips()[0];
    assert_eq!((clip.start, clip.length, clip.source_offset()), (0, 240_000, 72_000));
    let id = clip.source().unwrap();
    let save = fixture.dir.join("Saved/Converted.scraft");
    soundcraft_engine::io::save_session(&mut engine, save.to_str().unwrap()).unwrap();
    let source = engine.session().source(id).unwrap();
    let data = std::fs::read(save.parent().unwrap().join(&source.path)).unwrap();
    let (info, saved) = craft_audio::decode(&data, Some("wav")).unwrap();
    assert_eq!((info.sample_rate, info.channels, info.frames), (48_000, 2, 384_000));
    assert!((saved.channels[0][72_000] - 0.25).abs() < 0.01);
    assert!((saved.channels[1][72_000] + 0.5).abs() < 0.01);
}

#[test]
fn rust_reader_imports_constant_gain_as_a_single_editable_clip_adjustment() {
    let fixture = AafFolder::new();
    // pyaaf2 wrapped the first dialogue SourceClip in the standard MonoAudioGain operation
    // with a Rational Amplitude of 1/2. Other edits and both sources are the same fixture.
    let aaf = fixture.dir.join("Montaje sintético.aaf");
    std::fs::copy(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/synthetic-static-gain.aaf"), &aaf).unwrap();
    let mut engine = Engine::default();
    let preview = fixture.preview().unwrap();
    engine.execute("file.import_aaf", &json!({"plan": preview["plan"], "media_dir": fixture.dir, "selected": [0]})).unwrap();
    let clip = &engine.session().tracks[0].clips()[0];
    let (id, source, offset, start, end) = (clip.id, clip.source().unwrap(), clip.source_offset(), clip.start, clip.end());
    assert!((clip.gain_db - 20.0 * 0.5_f32.log10()).abs() < 1e-5);
    assert_eq!(engine.session().tracks[0].clips()[1].gain_db, 0.0);
    assert_eq!(engine.session().pool.get(source).unwrap().channel(0).unwrap()[offset as usize], 0.25);
    let media = fixture.dir.join("Diálogo á #1.wav");
    let original = std::fs::read(&media).unwrap();
    let render = |engine: &mut Engine, name| {
        let path = fixture.dir.join(name);
        engine.execute("file.bounce_mix", &json!({"path": path, "start": start + 1024, "end": end, "bit_depth": "32f"})).unwrap();
        let (_, audio) = craft_audio::decode(&std::fs::read(path).unwrap(), Some("wav")).unwrap();
        audio.channels[0][2048]
    };
    let adjusted = render(&mut engine, "Imported adjustment.wav");
    engine.execute("clip.gain", &json!({"clips": [id], "db": 0})).unwrap();
    let unity = render(&mut engine, "Unity adjustment.wav");
    assert!(unity > 0.1);
    assert!((adjusted / unity - 0.5).abs() < 1e-5, "adjusted {adjusted}, unity {unity}");
    engine.execute("edit.undo", &json!({})).unwrap();
    assert!((engine.session().find_clip(id).unwrap().1.gain_db - 20.0 * 0.5_f32.log10()).abs() < 1e-5);
    assert_eq!(std::fs::read(media).unwrap(), original);
}

#[test]
fn export_selected_aaf_keeps_sample_positions_offsets_and_linked_channel_order() {
    use soundcraft_model::{Clip, FileFormat};
    let fixture = AafFolder::new();
    let mut session = Session::new("Dub delivery", SampleRate::HZ_48000);
    session.frame_rate = soundcraft_time::FrameRate::Fps25;
    session.timecode_start = 3600 * 48_000;
    for (name, layout, levels, start, offset) in [
        ("Dialog", ChannelFormat::Mono, vec![0.125], 4099, 311),
        ("Atmosphere", ChannelFormat::Stereo, vec![0.25, -0.5], 5099, 800),
        ("Unselected", ChannelFormat::Mono, vec![0.75], 4301, 100),
    ] {
        let track = session.add_track(TrackKind::Audio, layout, Some(name));
        let audio = AudioBuffer { sample_rate: 48_000, channels: levels.into_iter().map(|level| vec![level; 8_000]).collect() };
        let source = soundcraft_engine::io::add_source(&mut session, name, audio, None, FileFormat::Wav);
        let clip = Clip::audio(session.new_clip_id(), name, source, offset, start, 3_000);
        soundcraft_engine::edit::place_clip(&mut session, track, clip);
    }
    let mut engine = Engine::new(session);
    engine.execute("edit.select", &json!({"tracks": ["Dialog", "Atmosphere"], "start": 4301, "end": 7200})).unwrap();
    let before = engine.session().to_json().unwrap();
    let path = fixture.dir.join("Selected Dub.aaf");
    let collision = fixture.dir.join("Selected Dub-source-2.wav");
    std::fs::write(&collision, b"another export").unwrap();
    assert!(engine.execute("file.export_aaf", &json!({"path": path})).is_err());
    assert_eq!(std::fs::read(&collision).unwrap(), b"another export");
    assert!(!fixture.dir.join("Selected Dub-source-1.wav").exists());
    assert!(!path.exists());
    std::fs::remove_file(collision).unwrap();
    let exported = engine.execute("file.export_aaf", &json!({"path": path})).unwrap();
    assert_eq!(exported["tracks"], 2);
    assert_eq!(exported["clips"], 2);
    let media = exported["media"].as_array().unwrap();
    assert_eq!(media.len(), 2);
    assert_eq!(engine.session().to_json().unwrap(), before);
    let bytes = std::fs::read(&path).unwrap();
    assert!(engine.execute("file.export_aaf", &json!({"path": path})).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), bytes);

    let mut round_trip = Engine::default();
    let plan = round_trip.execute("file.preview_aaf", &json!({"path": path, "media_dir": fixture.dir})).unwrap();
    round_trip.execute("file.import_aaf", &json!({"plan": plan["plan"], "media_dir": fixture.dir, "selected":[0,1]})).unwrap();
    let restored = round_trip.session();
    assert_eq!(restored.timecode_start, engine.session().timecode_start);
    assert_eq!(restored.tracks.iter().map(|track| track.name.as_str()).collect::<Vec<_>>(), ["Dialog", "Atmosphere"]);
    for (track, expected) in restored.tracks.iter().zip([(4301, 2798, 513), (5099, 2101, 800)]) {
        let clip = &track.clips()[0];
        assert_eq!((clip.start, clip.length, clip.source_offset()), expected);
    }
    for (file, levels) in media.iter().zip([vec![0.125], vec![0.25, -0.5]]) {
        let (_, audio) = craft_audio::decode(&std::fs::read(file.as_str().unwrap()).unwrap(), Some("wav")).unwrap();
        assert_eq!(audio.frames(), 8_000);
        assert_eq!(usize::from(audio.num_channels()), levels.len());
        for (channel, level) in audio.channels.iter().zip(levels) {
            assert!((channel[1_000] - level).abs() < 1e-6);
        }
    }
}

#[test]
fn linked_aaf_preserves_editable_mono_and_stereo_gain_with_unattenuated_sidecars() {
    use soundcraft_model::{Clip, FileFormat};
    let fixture = AafFolder::new();
    let mut session = Session::new("Static gain handoff", SampleRate::HZ_48000);
    for (name, format, levels, gains) in [
        ("Mono Guide", ChannelFormat::Mono, vec![0.25], vec![-6.020_6, 0.0, -144.0]),
        ("Stereo Room", ChannelFormat::Stereo, vec![0.125, -0.375], vec![6.020_6]),
    ] {
        let track = session.add_track(TrackKind::Audio, format, Some(name));
        let audio = AudioBuffer { sample_rate: 48_000, channels: levels.into_iter().map(|level| vec![level; 8_000]).collect() };
        let source = soundcraft_engine::io::add_source(&mut session, name, audio, None, FileFormat::Wav);
        for (index, gain) in gains.into_iter().enumerate() {
            let index = index as i64;
            let mut clip = Clip::audio(session.new_clip_id(), name, source, 123 + index * 601, 2_007 + index * 1_725, 1_303);
            clip.gain_db = gain;
            soundcraft_engine::edit::place_clip(&mut session, track, clip);
        }
    }
    let mut e = Engine::new(session);
    let before = e.session().to_json().unwrap();
    let path = fixture.dir.join("Selected Gains.aaf");
    let result = e.execute("file.export_aaf", &json!({"path": path, "tracks": ["Mono Guide", "Stereo Room"]})).unwrap();
    assert_eq!(result["clips"], 4);
    let media = result["media"].as_array().unwrap();
    assert_eq!(media.len(), 2, "reused source uses one linked WAV");
    for (path, levels) in media.iter().zip([vec![0.25], vec![0.125, -0.375]]) {
        let (_, audio) = craft_audio::decode(&std::fs::read(path.as_str().unwrap()).unwrap(), Some("wav")).unwrap();
        assert_eq!(audio.frames(), 8_000);
        assert_eq!(audio.channels.len(), levels.len());
        for (channel, level) in audio.channels.iter().zip(levels) {
            assert_eq!(channel[2000], level);
        }
    }
    assert_eq!(e.session().to_json().unwrap(), before);

    let preview = e.execute("file.preview_aaf", &json!({"path": path})).unwrap();
    let mut reopened = Engine::default();
    reopened.execute("file.import_aaf", &json!({"path": path, "plan": preview["plan"], "selected": [0, 1]})).unwrap();
    for (original, restored) in e.session().tracks.iter().zip(&reopened.session().tracks) {
        assert_eq!(original.clips().len(), restored.clips().len());
        for (original, restored) in original.clips().iter().zip(restored.clips()) {
            assert_eq!((restored.start, restored.length, restored.source_offset()), (original.start, original.length, original.source_offset()));
            assert!((restored.gain_db - original.gain_db).abs() < 0.005, "expected {}, saw {}", original.gain_db, restored.gain_db);
        }
    }
}

#[test]
fn linked_aaf_renders_only_the_crossfade_and_keeps_original_surrounding_media() {
    use soundcraft_model::{Clip, Fade, FadeShape, FileFormat};
    use soundcraft_time::Range;

    let fixture = AafFolder::new();
    let mut session = Session::new("Crossfade handoff", SampleRate::HZ_48000);
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Dialog pair"));
    let source = |session: &mut Session, name, levels: [f32; 2]| {
        let buffer = AudioBuffer { sample_rate: 48_000, channels: levels.into_iter().map(|level| vec![level; 8_000]).collect() };
        soundcraft_engine::io::add_source(session, name, buffer, None, FileFormat::Wav)
    };
    let left = source(&mut session, "First microphone", [0.25, -0.125]);
    let right = source(&mut session, "Second microphone", [-0.25, 0.5]);
    let mut outgoing = Clip::audio(session.new_clip_id(), "First edit", left, 700, 1_200, 4_800);
    let mut incoming = Clip::audio(session.new_clip_id(), "Second edit", right, 900, 3_600, 4_800);
    outgoing.fade_out = Fade { len: 2_400, shape: FadeShape::Linear, curvature: 0.25 };
    incoming.fade_in = Fade { len: 2_400, shape: FadeShape::EqualPower, curvature: -0.3 };
    session.track_mut(track).unwrap().playlist_mut().unwrap().clips = vec![outgoing, incoming];
    let expected_mix = soundcraft_mix::render_clips(&session, track, Range::new(2_000, 8_000));
    let expected_fade = soundcraft_mix::render_clips(&session, track, Range::new(3_600, 6_000));
    let mut exporter = Engine::new(session);
    let before = exporter.session().to_json().unwrap();
    let path = fixture.dir.join("Crossfade handoff.aaf");
    let result =
        exporter.execute("file.export_aaf", &json!({"path": path, "tracks": [track], "start": 2000, "end": 8000, "render_fades": true})).unwrap();
    assert_eq!(result["rendered_fades"], 1);
    assert_eq!(result["clips"], 3);
    assert_eq!(exporter.session().to_json().unwrap(), before);
    assert!(exporter.undo_label().is_none());
    let wave = |index: usize| {
        let bytes = std::fs::read(result["media"][index].as_str().unwrap()).unwrap();
        craft_audio::decode(&bytes, Some("wav")).unwrap().1
    };
    let tol = 2.0 / 8388608.0;
    let compare = |actual: &[Vec<f32>], expected: &[Vec<f32>]| {
        assert_eq!(actual.len(), expected.len());
        for (actual, expected) in actual.iter().zip(expected) {
            assert_eq!(actual.len(), expected.len());
            assert!(actual.iter().zip(expected).all(|(actual, expected)| (actual - expected).abs() <= tol));
        }
    };
    compare(&wave(0).channels, &[vec![0.25; 8_000], vec![-0.125; 8_000]]);
    compare(&wave(1).channels, &expected_fade);
    compare(&wave(2).channels, &[vec![-0.25; 8_000], vec![0.5; 8_000]]);
    let mut imported = Engine::default();
    let plan = imported.execute("file.preview_aaf", &json!({"path": path, "media_dir": fixture.dir})).unwrap();
    imported.execute("file.import_aaf", &json!({"plan": plan["plan"], "media_dir": fixture.dir, "selected": [0]})).unwrap();
    let reloaded = &imported.session().tracks[0];
    assert_eq!(
        reloaded.clips().iter().map(|clip| (clip.start, clip.length, clip.source_offset())).collect::<Vec<_>>(),
        [(2_000, 1_600, 1_500), (3_600, 2_400, 0), (6_000, 2_000, 3_300)]
    );
    compare(&soundcraft_mix::render_clips(imported.session(), reloaded.id, Range::new(2_000, 8_000)), &expected_mix);
}

fn generated_omf(dir: &std::path::Path, transition: bool) -> PathBuf {
    use craft_aaf::model::{CClip, CItem, CKind, CTrack, CTransition, Composition, Document, Source};
    use craft_aaf::time::{FrameRate, Tick};
    let tick = |frames| Tick::from_units(frames, 48_000);
    let mut sources = Vec::new();
    let mut tracks = Vec::new();
    for (index, (name, level)) in [("Voice", 8192_i16), ("Room", -16384_i16)].into_iter().enumerate() {
        let pcm: Vec<u8> = (0..8_000).flat_map(|_| level.to_le_bytes()).collect();
        let external = index == 1;
        let filename = "OMF room tone.wav";
        if external {
            std::fs::write(dir.join(filename), craft_audio::essence_pcm::wav_file(&pcm, 1, 48_000, 16)).unwrap();
        }
        sources.push(Source {
            key: format!("test:{index}"),
            name: name.into(),
            kind: CKind::Sound,
            path: external.then(|| filename.into()),
            channel: None,
            channels: 1,
            file_channels: 1,
            width: 0,
            height: 0,
            frame_rate: FrameRate::FPS_25,
            sample_rate: 48_000,
            bits: 16,
            length: tick(8_000),
            offset: Tick::ZERO,
            start_tc: None,
            tc_rate: FrameRate::FPS_25,
            embedded: (!external).then_some(pcm),
            markers: Vec::new(),
            nested: None,
        });
        let clip = CClip { len: tick(1_440), source: index, start: tick(480 + index as i64 * 10), gain: None, name: format!("{name} edit") };
        let mut items = vec![CItem::Filler(tick(900 + index as i64 * 50)), CItem::Clip(clip.clone())];
        if transition && index == 0 {
            items.push(CItem::Transition(CTransition { len: tick(240), cut: tick(120), effect: "constant_power".into() }));
            items.push(CItem::Clip(clip));
        }
        tracks.push(CTrack { kind: CKind::Sound, name: name.into(), number: index as u32 + 1, channels: 1, items });
    }
    let composition = Composition {
        name: "Generated OMF".into(),
        aaf_mob_id: None,
        rate: FrameRate::FPS_25,
        sample_rate: 48_000,
        width: 1920,
        height: 1080,
        start_tc: 90_000,
        drop: false,
        tracks,
        markers: Vec::new(),
    };
    let document = Document { compositions: vec![composition], sources, ..Document::default() };
    let id = craft_aaf::Identity { company: "Craft", product: "SoundCraft tests", version: "1", platform: "test", product_id: *b"soundcraft-test." };
    let data = craft_aaf::omf::write(&document, &id, &mut craft_aaf::Report::default()).unwrap();
    let path = dir.join(if transition { "Unsupported OMF transition.omf" } else { "PCM room tone.omf" });
    std::fs::write(&path, data).unwrap();
    path
}

#[test]
fn omf_imports_embedded_and_linked_pcm_edits_with_source_offsets_and_one_undo() {
    let fixture = AafFolder::new();
    let path = generated_omf(&fixture.dir, false);
    let mut engine = Engine::default();
    let before = engine.session().to_json().unwrap();
    let report = engine.execute("file.import_omf", &json!({"path": path})).unwrap();
    assert_eq!(report["sources"], 2);
    let session = engine.session();
    assert_eq!(session.timecode_start, 172_800_000);
    for (track, (name, start, offset, level)) in session.tracks.iter().zip([("Voice", 900, 480, 0.25), ("Room", 950, 490, -0.5)]) {
        assert_eq!(track.name, name);
        let clip = &track.clips()[0];
        assert_eq!((clip.start, clip.length, clip.source_offset()), (start, 1_440, offset));
        let audio = session.pool.get(clip.source().unwrap()).unwrap();
        assert_eq!(audio.channel(0).unwrap()[offset as usize], level);
    }
    engine.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(engine.session().to_json().unwrap(), before);
}

#[test]
fn omf_rejects_unsupported_transitions_without_appending_any_tracks() {
    let fixture = AafFolder::new();
    let path = generated_omf(&fixture.dir, true);
    let mut engine = existing();
    let before = engine.session().to_json().unwrap();
    let error = engine.execute("file.import_omf", &json!({"path": path})).unwrap_err();
    assert!(error.to_string().contains("OMF transitions are unsupported"), "{error}");
    assert_eq!(engine.session().to_json().unwrap(), before);
    assert!(engine.undo_label().is_none());
}

#[test]
fn omf_exports_selected_edits_order_offsets_and_relative_media_manifest() {
    use soundcraft_model::Clip;
    let fixture = AafFolder::new();
    let original = generated_omf(&fixture.dir, false);
    let mut engine = Engine::default();
    engine.execute("file.import_omf", &json!({"path": original})).unwrap();
    let session = engine.session_mut();
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Unselected"));
    let source = session.sources[0].id;
    let clip = Clip::audio(session.new_clip_id(), "Skipped", source, 0, 1_000, 900);
    soundcraft_engine::edit::place_clip(session, track, clip);
    let path = fixture.dir.join("Selected legacy edits.omf");
    let report = engine.execute("file.export_omf", &json!({"path": path, "tracks": ["Room", "Voice"], "start": 1000, "end": 1800})).unwrap();
    assert_eq!(report["tracks"], 2);
    assert_eq!(report["clips"], 2);
    let manifest_path = report["manifest"].as_str().unwrap();
    let manifest: Value = serde_json::from_slice(&std::fs::read(manifest_path).unwrap()).unwrap();
    assert_eq!(manifest["document"], "Selected legacy edits.omf");
    assert_eq!(manifest["tracks"], json!(["Voice", "Room"]));
    let waves = manifest["media"].as_array().unwrap();
    assert_eq!(waves.len(), 2);
    for wave in waves {
        let file = std::path::Path::new(wave["file"].as_str().unwrap());
        assert_eq!(file.components().count(), 1);
        let audio = craft_audio::probe(&std::fs::read(fixture.dir.join(file)).unwrap(), Some("wav")).unwrap();
        assert_eq!((audio.sample_rate, audio.channels, audio.frames), (48_000, 1, 8_000));
    }

    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(&bytes[bytes.len() - 12..bytes.len() - 10], &2_u16.to_be_bytes());
    let mut reopened = Engine::default();
    reopened.execute("file.import_omf", &json!({"path": path})).unwrap();
    let session = reopened.session();
    assert_eq!(session.tracks.len(), 2);
    for (track, (name, offset, level)) in session.tracks.iter().zip([("Voice", 580, 0.25), ("Room", 540, -0.5)]) {
        assert_eq!(track.name, name);
        let clip = &track.clips()[0];
        assert_eq!((clip.start, clip.length, clip.source_offset()), (1_000, 800, offset));
        assert_eq!(session.pool.get(clip.source().unwrap()).unwrap().channel(0).unwrap()[offset as usize], level);
    }
}

#[test]
fn missing_media_is_reported_and_its_edits_skipped_without_failing_the_import() {
    let f = AafFolder::new();
    std::fs::remove_file(f.dir.join("Diálogo á #1.wav")).unwrap();
    let preview = f.preview().unwrap();
    let plan = &preview["plan"];
    let missing: Vec<_> = plan["warnings"].as_array().unwrap().iter().filter_map(|w| w.as_str()).filter(|w| w.starts_with("Missing media")).collect();
    assert_eq!(missing.len(), 1, "{missing:?}");
    assert!(missing[0].contains("Diálogo á #1.wav") && missing[0].contains("2 edit(s) skipped"), "{}", missing[0]);
    // The dialogue track keeps its name but loses its two edits; the ambience edit is intact.
    assert_eq!(plan["tracks"][0]["clips"].as_array().unwrap().len(), 0);
    assert_eq!(plan["tracks"][1]["clips"].as_array().unwrap().len(), 1);
    assert_eq!(plan["sources"].as_array().unwrap().len(), 1);
    let mut e = Engine::default();
    e.execute("file.import_aaf", &json!({"plan": plan, "media_dir": f.dir, "selected": [0, 1]})).unwrap();
    let edits: Vec<_> = e.session().tracks.iter().flat_map(|t| t.clips()).map(|c| (c.start, c.length, c.source_offset())).collect();
    assert_eq!(edits, [(0, 240000, 72000)]);

    // With no media at all there is nothing to import.
    std::fs::remove_file(f.dir.join("Ambiente estéreo.wav")).unwrap();
    let err = f.preview().unwrap_err().to_string();
    assert!(err.contains("none of the referenced files were found"), "{err}");
}

#[test]
fn saves_selected_aaf_omissions_with_exact_destination_intervals_and_reasons() {
    let f = AafFolder::new();
    let missing_name = "Diálogo á #1.wav";
    std::fs::remove_file(f.dir.join(missing_name)).unwrap();
    let preview = f.preview().unwrap();
    let plan = &preview["plan"];
    assert_eq!(preview["translation_report"]["skipped_edits"][0]["start_sample"], 48_000);

    let mut e = existing();
    let unaffected = e.execute("file.import_aaf", &json!({"plan": plan, "media_dir": f.dir, "selected": [1]})).unwrap();
    assert_eq!(unaffected["translation_report"]["skipped_edits"], json!([]));
    let report = e
        .execute("file.import_aaf", &json!({"plan": plan, "media_dir": f.dir, "selected": [0, 1], "mapping": "relative", "offset_samples": 137}))
        .unwrap();
    let report = &report["translation_report"];
    let path = f.dir.join("Translations.json");
    let exists = f.dir.join("Existing.json");
    std::fs::write(&exists, b"keep this file").unwrap();
    let before = e.session().to_json().unwrap();
    let undo = e.undo_label().map(str::to_owned);

    let allowed = f.dir.join("allowed");
    std::fs::create_dir(&allowed).unwrap();
    let write_roots = file_access::AutomationRoots::new(&[], &[allowed.as_path()]).unwrap();
    assert!(file_access::confine(write_roots.as_ref(), || e.execute("file.export_aaf_report", &json!({"path": path, "report": report}))).is_err());
    assert!(!path.exists());
    assert!(e.execute("file.export_aaf_report", &json!({"path": exists, "report": report})).is_err());
    assert_eq!(std::fs::read(&exists).unwrap(), b"keep this file");
    let saved = e.execute("file.export_aaf_report", &json!({"path": path, "report": report})).unwrap();
    assert_eq!(saved["skipped_edits"], 2);
    assert_eq!(e.session().to_json().unwrap(), before);
    assert_eq!(e.undo_label().map(str::to_owned), undo);

    let translation: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(translation["schema_version"], 1);
    assert_eq!(translation["composition"], "Clase AAF — cortes y handles");
    assert_eq!(translation["sample_rate"], 48_000);
    let edits = translation["skipped_edits"].as_array().unwrap();
    assert_eq!(edits.len(), 2);
    for (edit, (start, end)) in edits.iter().zip([(48_137, 144_137), (192_137, 240_137)]) {
        assert_eq!(edit["track"], "01 Diálogo");
        assert_eq!(edit["track_index"], 0);
        assert_eq!(edit["start_sample"], start);
        assert_eq!(edit["end_sample"], end);
        assert_eq!(edit["reason"], "missing_media");
        assert!(edit["media"].as_str().unwrap().ends_with(missing_name));
    }
}

#[test]
fn media_that_is_present_but_not_a_wav_still_fails() {
    let f = AafFolder::new();
    std::fs::write(f.dir.join("Diálogo á #1.wav"), b"RIFF\0\0\0\0WAVEnot audio").unwrap();
    assert!(f.preview().is_err());
}

/// The fixture with its first WAV locator (`Di%C3%A1logo%20%C3%A1%20%231.wav`, 32 UTF-16 units)
/// replaced by `url`, padded to the same length so the property stream stays well formed.
fn with_locator(f: &AafFolder, url: &str) -> soundcraft_engine::Result<Value> {
    let original = "Di%C3%A1logo%20%C3%A1%20%231.wav";
    assert_eq!(url.encode_utf16().count(), original.encode_utf16().count(), "{url}");
    let aaf = f.dir.join("Montaje sintético.aaf");
    let mut bytes = std::fs::read(&aaf).unwrap();
    let from: Vec<u8> = original.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let to: Vec<u8> = url.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let at = bytes.windows(from.len()).position(|w| w == from.as_slice()).unwrap();
    bytes[at..at + to.len()].copy_from_slice(&to);
    std::fs::write(&aaf, bytes).unwrap();
    f.preview()
}

#[test]
fn locators_that_try_to_leave_the_aaf_folder_are_refused() {
    for url in [
        "../../../../../../etc/passwd.wav",
        "%2E%2E/%2E%2E/%2E%2E/secret1.wav",
        "file:///tmp/../etc/shadow000.wav",
        "http://evil.example/payload0.wav",
        "file://server/share/payload0.wav",
        "Di%C3%A1logo%20%C3%A1%20%231.wa/",
        "Di%C3%A1logo%20%C3%A1%20%001.wav",
    ] {
        let f = AafFolder::new();
        let err = with_locator(&f, url).unwrap_err().to_string();
        assert!(err.contains("ocator"), "{url}: {err}");
    }
}

#[test]
fn an_absolute_locator_only_names_a_file_in_the_chosen_media_folder() {
    // A locator pointing anywhere on disk is reduced to its file name and looked up only in the
    // media folder the user chose: the real file elsewhere is never opened.
    let f = AafFolder::new();
    let preview = with_locator(&f, "file:///etc/Dlogo%20%C3%A1_1.wav").unwrap();
    let w: Vec<_> = preview["plan"]["warnings"].as_array().unwrap().iter().filter_map(|w| w.as_str()).collect();
    assert!(
        w.iter().any(
            |w| w.starts_with("Missing media") && w.contains(&std::fs::canonicalize(&f.dir).unwrap().join("Dlogo á_1.wav").display().to_string())
        ),
        "{w:?}"
    );
}

/// Offsets into a structured-storage (CFB) file, enough to rewrite one FAT entry.
struct Cfb {
    bytes: Vec<u8>,
    sector: usize,
}
impl Cfb {
    fn new(bytes: Vec<u8>) -> Self {
        let sector = 1 << u16::from_le_bytes([bytes[0x1E], bytes[0x1F]]);
        Self { bytes, sector }
    }
    fn u32_at(&self, at: usize) -> u32 {
        u32::from_le_bytes(self.bytes[at..at + 4].try_into().unwrap())
    }
    fn fat_entry(&self, i: u32) -> usize {
        let per = self.sector / 4;
        let fat_sector = self.u32_at(0x4C + 4 * (i as usize / per));
        (fat_sector as usize + 1) * self.sector + 4 * (i as usize % per)
    }
    fn chain(&self, start: u32) -> Vec<u32> {
        let mut out = vec![start];
        while let next @ 0..=0xFFFF_FFF9 = self.u32_at(self.fat_entry(*out.last().unwrap())) {
            out.push(next);
        }
        out
    }
    fn point(&mut self, from: u32, to: u32) {
        let at = self.fat_entry(from);
        self.bytes[at..at + 4].copy_from_slice(&to.to_le_bytes());
    }
}

/// Whether the preview found the dialogue file in the media folder, relinked from `locator`.
fn found_in_media_folder(f: &AafFolder, preview: &Value) {
    let plan = &preview["plan"];
    let warnings: Vec<_> = plan["warnings"].as_array().unwrap().iter().filter_map(|w| w.as_str()).collect();
    assert!(!warnings.iter().any(|w| w.starts_with("Missing media")), "{warnings:?}");
    assert_eq!(plan["sources"].as_array().unwrap().len(), 2, "{warnings:?}");
    let found = std::fs::canonicalize(&f.dir).unwrap().join("Diálogo á #1.wav");
    assert_eq!(plan["sources"][0]["path"], json!(found.display().to_string()));
    assert!(warnings.iter().any(|w| w.starts_with("Relinked ")), "{warnings:?}");
}

#[test]
fn a_locator_from_a_mac_finds_its_file_in_the_chosen_media_folder() {
    let f = AafFolder::new();
    let preview = with_locator(&f, "file:///Users/Diálogo á %231.wav").unwrap();
    found_in_media_folder(&f, &preview);
}

#[test]
fn a_locator_from_windows_finds_its_file_in_the_chosen_media_folder() {
    let f = AafFolder::new();
    let preview = with_locator(&f, "file:///C:/me/Diálogo á %231.wav").unwrap();
    found_in_media_folder(&f, &preview);
}

#[test]
fn looped_sector_chains_fail_instead_of_hanging() {
    let fixture = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/synthetic-two-tracks.aaf")).unwrap();
    let base = Cfb::new(fixture);
    let root_start = base.u32_at(base.sector + 0x74);
    // (chain, start sector): directory, mini FAT, mini stream (root entry).
    let chains = [("directory", base.u32_at(0x30)), ("mini FAT", base.u32_at(0x3C)), ("mini stream", root_start)];
    for (name, start) in chains {
        let chain = base.chain(start);
        assert!(chain.len() >= 2, "{name}: fixture chain too short to loop");
        let last = *chain.last().unwrap();
        // Back to the start, and onto itself in the middle (a sector reached twice).
        for (from, to) in [(last, start), (chain[1], chain[1])] {
            let mut cfb = Cfb::new(base.bytes.clone());
            cfb.point(from, to);
            let f = AafFolder::new();
            let aaf = f.dir.join("Montaje sintético.aaf");
            std::fs::write(&aaf, &cfb.bytes).unwrap();
            let (tx, rx) = std::sync::mpsc::channel();
            let media = f.dir.clone();
            std::thread::spawn(move || {
                let _ = tx.send(Engine::default().execute("file.preview_aaf", &json!({"path": aaf, "media_dir": media})).map(|_| ()));
            });
            let result =
                rx.recv_timeout(std::time::Duration::from_secs(30)).unwrap_or_else(|_| panic!("{name} {from}->{to}: reader did not terminate"));
            assert!(result.is_err(), "{name} {from}->{to}: a looped chain was accepted");
        }
    }
}

#[test]
fn relinked_sources_are_reported_once_however_many_edits_use_them() {
    let f = AafFolder::new();
    let moved = f.dir.join("moved media");
    std::fs::create_dir(&moved).unwrap();
    for name in ["Diálogo á #1.wav", "Ambiente estéreo.wav"] {
        std::fs::rename(f.dir.join(name), moved.join(name)).unwrap();
    }
    let aaf = f.dir.join("Montaje sintético.aaf");
    let preview = Engine::default().execute("file.preview_aaf", &json!({"path": aaf, "media_dir": moved})).unwrap();
    let relinks = preview["plan"]["warnings"].as_array().unwrap().iter().filter(|w| w.as_str().unwrap().starts_with("Relinked ")).count();
    // Three edits, two source files: the dialogue source is used twice.
    assert_eq!(relinks, 2);
    assert_eq!(preview["plan"]["sources"].as_array().unwrap().len(), 2);
}

#[test]
fn an_unknown_composition_id_is_refused() {
    let f = AafFolder::new();
    let aaf = f.dir.join("Montaje sintético.aaf");
    let err = Engine::default()
        .execute("file.preview_aaf", &json!({"path": aaf, "media_dir": f.dir, "composition": "urn:smpte:umid:00"}))
        .unwrap_err()
        .to_string();
    assert!(err.contains("Choose exactly one composition"), "{err}");
}

#[test]
fn repeated_local_mob_references_fail_before_property_expansion() {
    // A small index can otherwise expand one storage's properties once per repeated reference.
    let mut bytes = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/synthetic-two-tracks.aaf")).unwrap();
    let mut index = Vec::new();
    {
        let mut cfb = cfb::CompoundFile::open(Cursor::new(bytes.as_slice())).unwrap();
        cfb.open_stream("/Header-2/Content-3b03/Mobs-1901 index").unwrap().read_to_end(&mut index).unwrap();
    }
    let count = u32::from_le_bytes(index[0..4].try_into().unwrap()) as usize;
    let key_size = usize::from(index[14]);
    assert!(count >= 2 && matches!(key_size, 16 | 32));
    let entry = 8 + key_size;
    let original_index = index.clone();
    let first_local = index[15..19].to_vec();
    index[15 + entry..19 + entry].copy_from_slice(&first_local);

    // This small stream is contiguous in the fixture's mini stream; replace only its index bytes.
    let at = bytes.windows(original_index.len()).position(|window| window == original_index.as_slice()).unwrap();
    bytes[at..at + index.len()].copy_from_slice(&index);

    let f = AafFolder::new();
    std::fs::write(f.dir.join("Montaje sintético.aaf"), bytes).unwrap();
    let err = f.preview().unwrap_err().to_string();
    assert!(err.contains("duplicate local reference in mobs"), "{err}");
}

/// A FilmCraft-style AAF that references one external mono PCM WAV per channel, written by the
/// shared `craft-aaf` writer around WAVs generated here.
struct MonoWavAaf {
    dir: PathBuf,
}
impl MonoWavAaf {
    fn new(wav_channels: usize) -> Self {
        use craft_aaf::model::{CClip, CItem, CKind, CTrack, Composition, Document, Source};
        use craft_aaf::time::{FrameRate, Tick};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!("soundcraft-aaf-mono-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir(&dir).unwrap();
        let frames = 96_000;
        let options = EncodeOptions::new(craft_audio::EncodeFormat::Wav).with_bit_depth(BitDepth::Int16);
        let mut sources = Vec::new();
        let mut tracks = Vec::new();
        for (i, name) in ["Dialogue.A1.wav", "Dialogue.A2.wav"].into_iter().enumerate() {
            let audio = AudioBuffer { sample_rate: 48000, channels: vec![vec![0.25; frames]; wav_channels] };
            let path = dir.join(name);
            std::fs::write(&path, craft_audio::encode(&audio, &options).unwrap()).unwrap();
            sources.push(Source {
                key: "item:1".into(),
                name: name.into(),
                kind: CKind::Sound,
                path: Some(path.display().to_string()),
                channel: None,
                channels: 1,
                file_channels: 1,
                width: 0,
                height: 0,
                frame_rate: FrameRate::FPS_25,
                sample_rate: 48000,
                bits: 16,
                length: Tick::from_units(frames as i64, 48000),
                offset: Tick::ZERO,
                start_tc: None,
                tc_rate: FrameRate::FPS_25,
                embedded: None,
                markers: Vec::new(),
                nested: None,
            });
            let clip = CClip { len: Tick::from_units(25, 25), source: i, start: Tick::ZERO, gain: None, name: format!("Cut {}", i + 1) };
            tracks.push(CTrack {
                kind: CKind::Sound,
                name: format!("A{}", i + 1),
                number: i as u32 + 1,
                channels: 1,
                items: vec![CItem::Clip(clip)],
            });
        }
        let composition = Composition {
            name: "Separate mono".into(),
            aaf_mob_id: None,
            rate: FrameRate::FPS_25,
            sample_rate: 48000,
            width: 1920,
            height: 1080,
            start_tc: 0,
            drop: false,
            tracks,
            markers: Vec::new(),
        };
        let doc = Document { compositions: vec![composition], sources, ..Document::default() };
        let identity =
            craft_aaf::Identity { company: "Craft", product: "soundcraft tests", version: "1", platform: "test", product_id: *b"soundcraft-test." };
        let bytes =
            craft_aaf::aaf::write(&doc, &craft_aaf::aaf::WriteOptions { identity, small_sectors: false }, &mut craft_aaf::Report::default()).unwrap();
        std::fs::write(dir.join("Separate mono.aaf"), bytes).unwrap();
        Self { dir }
    }
    fn preview(&self) -> soundcraft_engine::Result<Value> {
        Engine::default().execute("file.preview_aaf", &json!({"path": self.dir.join("Separate mono.aaf"), "media_dir": self.dir}))
    }
}
impl Drop for MonoWavAaf {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn separate_mono_pcm_wav_aaf_imports_one_mono_track_per_file() {
    let f = MonoWavAaf::new(1);
    let preview = f.preview().unwrap();
    let plan = &preview["plan"];
    let channels: Vec<_> = plan["sources"].as_array().unwrap().iter().map(|s| s["channels"].as_u64().unwrap()).collect();
    assert_eq!(channels, [1, 1]);
    let mut e = Engine::default();
    e.execute("file.import_aaf", &json!({"plan": plan, "media_dir": f.dir, "selected": [0, 1]})).unwrap();
    assert_eq!(e.session().tracks.len(), 2);
    assert!(e.session().tracks.iter().all(|t| t.channels() == 1 && t.clips().len() == 1));
    let sources: Vec<_> = e.session().tracks.iter().map(|t| t.clips()[0].source()).collect();
    assert_ne!(sources[0], sources[1], "each channel file is its own source");
}

#[test]
fn a_pcm_descriptor_whose_channel_count_differs_from_its_wav_is_refused() {
    let f = MonoWavAaf::new(2);
    let err = f.preview().unwrap_err().to_string();
    assert!(err.contains("channel counts differ"), "{err}");
}

/// Generate an independent AAF using the shared MIT reader/writer model and synthetic PCM.
fn embedded_aaf(wave_wrapped: bool) -> Vec<u8> {
    use craft_aaf::model::{CClip, CItem, CKind, CTrack, Composition, Document, Source};
    use craft_aaf::time::{FrameRate, Tick};

    let tick = |samples| Tick::from_units(samples, 48_000);
    let frames = 4_000;
    let pcm: Vec<u8> = (0..frames)
        .flat_map(|index| {
            let left: i16 = if index == 311 { 16_384 } else { 4_096 };
            let right: i16 = if index == frames - 1 { -24_576 } else { -8_192 };
            left.to_le_bytes().into_iter().chain(right.to_le_bytes())
        })
        .collect();
    let data = if wave_wrapped { craft_audio::essence_pcm::wav_file(&pcm, 2, 48_000, 16) } else { pcm };
    let source = Source {
        key: "embedded-stereo".into(),
        name: "Synthesized stereo".into(),
        kind: CKind::Sound,
        path: None,
        channel: None,
        channels: 2,
        file_channels: 2,
        width: 0,
        height: 0,
        frame_rate: FrameRate::FPS_25,
        sample_rate: 48_000,
        bits: 16,
        length: tick(frames),
        offset: Tick::ZERO,
        start_tc: None,
        tc_rate: FrameRate::FPS_25,
        embedded: Some(data),
        markers: Vec::new(),
        nested: None,
    };
    let track = CTrack {
        kind: CKind::Sound,
        name: "Embedded stereo".into(),
        number: 1,
        channels: 2,
        items: vec![
            CItem::Filler(tick(773)),
            CItem::Clip(CClip { len: tick(1_135), source: 0, start: tick(311), gain: None, name: "Sample-accurate cut".into() }),
            CItem::Filler(tick(12)),
        ],
    };
    let composition = Composition {
        name: "PCM stored inside the AAF".into(),
        aaf_mob_id: None,
        rate: FrameRate::FPS_25,
        sample_rate: 48_000,
        width: 1920,
        height: 1080,
        start_tc: 90_000,
        drop: false,
        tracks: vec![track],
        markers: Vec::new(),
    };
    let document = Document { compositions: vec![composition], sources: vec![source], ..Document::default() };
    let identity =
        craft_aaf::Identity { company: "Craft", product: "SoundCraft tests", version: "1", platform: "test", product_id: *b"soundcraft-test." };
    let mut report = craft_aaf::Report::default();
    let bytes = craft_aaf::aaf::write(&document, &craft_aaf::aaf::WriteOptions { identity, small_sectors: false }, &mut report).unwrap();
    let mut container = cfb::CompoundFile::open(Cursor::new(bytes)).unwrap();
    // The public writer numbers file slots from one. Set PhysicalTrackNumber to zero on
    // the generated file mob slot to designate the entire stereo stream, not channel one.
    let file_mob = container.walk().find(|entry| entry.clsid().to_string() == "0d010101-0101-3700-060e-2b3402060101").unwrap().path().to_owned();
    let slot = container
        .walk()
        .find(|entry| entry.path().starts_with(&file_mob) && entry.clsid().to_string() == "0d010101-0101-3b00-060e-2b3402060101")
        .unwrap()
        .path()
        .join("properties");
    let mut properties = Vec::new();
    container.open_stream(&slot).unwrap().read_to_end(&mut properties).unwrap();
    let property = craft_aaf::aaf::properties::Properties::new(&properties)
        .unwrap()
        .map(|property| property.unwrap())
        .find(|property| property.id == 0x4804)
        .unwrap();
    let start = property.payload.as_ptr().addr() - properties.as_ptr().addr();
    properties[start..start + 4].fill(0);
    use std::io::Write;
    container.open_stream(slot).unwrap().write_all(&properties).unwrap();
    container.flush().unwrap();
    container.into_inner().into_inner()
}

#[test]
fn imports_embedded_aaf_without_sidecars_with_exact_edits_and_pcm() {
    let f = Fixture::new();
    let dir = f.dir.join("AAF only");
    std::fs::create_dir(&dir).unwrap();
    for (name, wrapper) in [("Raw", false), ("Wrapped", true)] {
        let path = dir.join(format!("{name}.aaf"));
        std::fs::write(&path, embedded_aaf(wrapper)).unwrap();
        assert!(std::fs::read_dir(&dir).unwrap().all(|entry| entry.unwrap().path().extension().is_some_and(|ext| ext == "aaf")));
        let mut e = Engine::default();
        let roots = file_access::AutomationRoots::new(&[dir.as_path()], &[]).unwrap();
        let preview = file_access::confine(roots.as_ref(), || e.execute("file.preview_aaf", &json!({"path": path}))).unwrap();
        assert_eq!(preview["embedded_sources"], 1);
        assert!(preview["plan"]["sources"][0]["path"].as_str().unwrap().starts_with("aaf-embedded:urn:smpte:umid:"));
        assert!(preview.to_string().len() < 16_000, "the command response must contain metadata only");
        let import = json!({"path": path, "plan": preview["plan"], "selected": [0]});
        file_access::confine(roots.as_ref(), || e.execute("file.import_aaf", &import)).unwrap();

        let verify = |e: &Engine| {
            assert_eq!(e.session().timecode_start, 3600 * 48_000);
            let track = &e.session().tracks[0];
            let clip = &track.clips()[0];
            assert_eq!(track.channels(), 2);
            assert_eq!((clip.start, clip.length, clip.source_offset()), (773, 1_135, 311));
            let audio = e.session().pool.get(clip.source().unwrap()).unwrap();
            assert_eq!(audio.channel(0).unwrap().len(), 4_000);
            assert_eq!(audio.channel(0).unwrap()[311], 0.5);
            assert_eq!(audio.channel(0).unwrap()[310], 0.125);
            assert_eq!(audio.channel(1).unwrap()[311], -0.25);
            assert_eq!(audio.channel(1).unwrap()[3_999], -0.75);
        };
        verify(&e);
        let session_path = f.dir.join(format!("Collected {name}/Audio.scraft"));
        e.execute("session.save_as", &json!({"path": session_path})).unwrap();
        let mut reopened = Engine::default();
        reopened.execute("session.open", &json!({"path": session_path})).unwrap();
        verify(&reopened);
    }
}

#[test]
fn refuses_missing_or_truncated_referenced_aaf_essence_transactionally() {
    let f = Fixture::new();
    let path = f.dir.join("Damaged.aaf");
    let mut e = existing();
    let before = e.session().to_json().unwrap();
    let unrelated = f.dir.join("Unrelated root");
    std::fs::create_dir(&unrelated).unwrap();
    let roots = file_access::AutomationRoots::new(&[unrelated.as_path()], &[]).unwrap();
    for truncate in [false, true] {
        std::fs::write(&path, embedded_aaf(true)).unwrap();
        let preview = e.execute("file.preview_aaf", &json!({"path": path})).unwrap();
        let params = json!({"path": path, "plan": preview["plan"], "selected": [0]});
        assert!(file_access::confine(roots.as_ref(), || e.execute("file.preview_aaf", &json!({"path": path}))).is_err());
        assert!(file_access::confine(roots.as_ref(), || e.execute("file.import_aaf", &params)).is_err());
        {
            let mut storage = cfb::open_rw(&path).unwrap();
            let essence = storage
                .walk()
                .find(|entry| entry.is_storage() && entry.clsid().to_string() == "0d010101-0101-2300-060e-2b3402060101")
                .unwrap()
                .path()
                .to_path_buf();
            let data =
                storage.read_storage(essence).unwrap().find(|entry| entry.is_stream() && entry.name() != "properties").unwrap().path().to_path_buf();
            if truncate {
                let mut stream = storage.open_stream(data).unwrap();
                stream.set_len(123).unwrap();
            } else {
                storage.remove_stream(data).unwrap();
            }
            storage.flush().unwrap();
        }
        let preview_error = e.execute("file.preview_aaf", &json!({"path": path})).unwrap_err().to_string();
        assert!(preview_error.contains("EssenceData stream is missing") || preview_error.contains("truncated data"), "{preview_error}");
        assert!(e.execute("file.import_aaf", &params).is_err());
        assert_eq!(e.session().to_json().unwrap(), before);
        assert!(e.undo_label().is_none());
    }
}
