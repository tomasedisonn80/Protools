//! Generated stereo impulses with distinct levels expose altered frame timing and channel alignment.

use serde_json::{Value, json};
use soundcraft_engine::{Engine, io};
use soundcraft_model::{BitDepthSetting, ChannelFormat, Clip, FileFormat, Session, TrackId, TrackKind};
use soundcraft_time::Range;

fn fixture() -> (Engine, TrackId, Clip) {
    let mut session = Session { bit_depth: BitDepthSetting::Float32, ..Default::default() };
    let events = [(150, 0.2), (600, 0.3), (1200, 0.4), (1900, 0.5), (2450, 0.6), (2900, 0.7), (3560, 0.8)];
    let mut left = vec![0.0_f32; 4700];
    for (frame, amplitude) in events {
        left[256 + frame] = amplitude;
    }
    let right = left.iter().map(|sample| *sample * -0.5).collect();
    let audio = craft_audio::AudioBuffer { sample_rate: session.sample_rate.hz(), channels: vec![left, right] };
    let source = io::add_source(&mut session, "Generated pin test impulses", audio, None, FileFormat::Wav);
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Impulse timing"));
    let clip = Clip::audio(session.new_clip_id(), "Pin test impulses", source, 256, 4000, 4000);
    soundcraft_engine::edit::place_clip(&mut session, track, clip.clone());
    (Engine::new(session), track, clip)
}

fn anchors(engine: &mut Engine, clip: &Clip) -> Value {
    engine.execute("clip.warp_map", &json!({"clip": clip.id})).unwrap()["anchors"].clone()
}

fn move_to(engine: &mut Engine, clip: &Clip, source: i64, target: i64) -> Value {
    engine.execute("clip.warp_exterior", &json!({"clip": clip.id, "source": source, "target": target})).unwrap()
}

fn pcm(engine: &Engine, track: TrackId, start: i64, end: i64) -> Vec<Vec<f32>> {
    soundcraft_mix::render_clips(engine.session(), track, Range::new(start, end))
}

#[test]
fn exterior_warp_keeps_opposite_anchors_and_pcm_fixed() {
    let (mut engine, track, clip) = fixture();
    let dry = pcm(&engine, track, 0, 10_000);
    let initial_sources = engine.session().sources.len();
    engine.execute("clip.warp_anchors", &json!({"clip": clip.id, "anchors": [600, 1900, 2900]})).unwrap();
    let pinned = anchors(&mut engine, &clip);
    let right = move_to(&mut engine, &clip, 3560, 7890);
    assert_eq!(right["start"], clip.start);
    assert_eq!(right["end"], 8550);
    assert_eq!(right["anchors"], pinned);
    let longer = pcm(&engine, track, 0, 10_000);
    for (dry, rendered) in dry.iter().zip(&longer) {
        assert_eq!(&dry[..6900], &rendered[..6900]);
        assert_eq!(dry[7560], rendered[7890]);
        assert_eq!(rendered[7560], 0.0);
    }
    assert_eq!(engine.session().sources.len(), initial_sources + 1);

    // Move the other exterior on the already-warped clip, leaving the first edit intact.
    let left = move_to(&mut engine, &clip, 150, 3925);
    assert_eq!(left["start"], 3700);
    assert_eq!(left["end"], right["end"]);
    assert_eq!(left["anchors"], pinned);
    let both = pcm(&engine, track, 0, 10_000);
    for ((dry, longer), rendered) in dry.iter().zip(&longer).zip(&both) {
        assert_eq!(&longer[4600..], &rendered[4600..]);
        assert_eq!(dry[4150], rendered[3925]);
        assert_eq!(rendered[4150], 0.0);
    }
    assert!(soundcraft_engine::edit::clip_has_elastic_processing(engine.session(), engine.session().find_clip(clip.id).unwrap().1));
    let bad = engine.execute("clip.warp_exterior", &json!({"clip": clip.id, "source": 1200, "target": 5000})).unwrap_err();
    assert!(bad.to_string().contains("outside the first or last anchor"));
    assert_eq!(pcm(&engine, track, 0, 10_000), both);
    engine.execute("edit.undo", &Value::Null).unwrap();
    assert_eq!(pcm(&engine, track, 0, 10_000), longer);
    engine.execute("edit.undo", &Value::Null).unwrap();
    assert_eq!(pcm(&engine, track, 0, 10_000), dry);
    assert_eq!(anchors(&mut engine, &clip), pinned);
    assert_eq!(engine.session().sources.len(), initial_sources);
}

#[test]
fn exterior_collision_and_source_event_crossing_leave_arrangement_intact() {
    let (mut engine, track, clip) = fixture();
    let neighbor = Clip::audio(engine.session_mut().new_clip_id(), "Neighbor", clip.source().unwrap(), 256, 8150, 400);
    soundcraft_engine::edit::place_clip(engine.session_mut(), track, neighbor.clone());
    engine.execute("clip.warp_anchors", &json!({"clip": clip.id, "anchors": [600, 2900]})).unwrap();
    let original = pcm(&engine, track, 0, 10_000);
    for (target, error) in [(6850, "same side"), (7890, "neighboring clips")] {
        let err = engine.execute("clip.warp_exterior", &json!({"clip": clip.id, "source": 3560, "target": target})).unwrap_err();
        assert!(err.to_string().contains(error));
        assert_eq!(engine.session().sources.len(), 1);
        assert_eq!(pcm(&engine, track, 0, 10_000), original);
        assert_eq!(engine.session().find_clip(neighbor.id).unwrap().1.range(), neighbor.range());
    }
}

#[test]
fn reset_retains_original_source_anchors_across_undo_reopen_and_a_new_warp() {
    let (mut engine, track, original) = fixture();
    let dry = pcm(&engine, track, 0, 10_000);
    let params = json!({"clip": original.id});
    // Start with an existing saved uniform pitch-preserving stretch, then edit both exteriors.
    engine.execute("track.elastic", &json!({"track": track, "algorithm": "polyphonic"})).unwrap();
    engine.execute("clip.elastic_properties", &json!({"clip": original.id, "ratio": 1.25})).unwrap();
    let baked_source = engine.session().find_clip(original.id).unwrap().1.source();
    let legacy_pcm = pcm(&engine, track, 0, 10_000);
    assert_ne!(legacy_pcm, dry);
    assert_ne!(baked_source, original.source());
    engine.execute("clip.warp_anchors", &json!({"clip": original.id, "anchors": [600, 1900, 2900]})).unwrap();
    let stretched_pins = anchors(&mut engine, &original);
    assert_eq!(
        stretched_pins,
        json!([
            {"source": 600, "target": 4750}, {"source": 1900, "target": 6375}, {"source": 2900, "target": 7625}
        ])
    );
    let right = move_to(&mut engine, &original, 3560, 8500);
    let both = move_to(&mut engine, &original, 150, 4010);
    assert!(both["start"].as_i64().unwrap() < original.start);
    assert_eq!(both["end"], right["end"]);
    assert_eq!(both["anchors"], stretched_pins);
    let warped_pcm = pcm(&engine, track, 0, 10_000);
    assert_ne!(warped_pcm, dry);

    let pin_positions = json!([{"source": 600, "target": 4600}, {"source": 1900, "target": 5900}, {"source": 2900, "target": 6900}]);
    let reset = engine.execute("clip.reset_warp", &params).unwrap();
    assert_eq!(reset["anchors"], pin_positions);
    assert_eq!(reset["timing_edited"], false);
    assert_eq!(engine.session().find_clip(original.id).unwrap().1, &original);
    assert_eq!(pcm(&engine, track, 0, 10_000), dry);
    engine.execute("edit.undo", &Value::Null).unwrap();
    assert_eq!(anchors(&mut engine, &original), stretched_pins);
    assert_eq!(pcm(&engine, track, 0, 10_000), warped_pcm);
    engine.execute("edit.redo", &Value::Null).unwrap();
    assert_eq!(anchors(&mut engine, &original), pin_positions);

    let dir = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "soundcraft-warp-anchors").unwrap();
    let path = dir.join("Warp anchors.scraft");
    let path = path.to_str().unwrap();
    io::save_session(&mut engine, path).unwrap();
    let mut reopened = Engine::default();
    assert!(io::open_session(&mut reopened, path).unwrap().is_empty());
    assert_eq!(anchors(&mut reopened, &original), pin_positions);
    assert_eq!(pcm(&reopened, track, 0, 10_000), dry);

    let edited = move_to(&mut reopened, &original, 3560, 7890);
    assert_eq!(edited["anchors"], pin_positions);
    let final_pcm = pcm(&reopened, track, 0, 10_000);
    for (dry, final_channel) in dry.iter().zip(final_pcm) {
        assert_eq!(&final_channel[..=6900], &dry[..=6900]);
        assert_eq!(final_channel[7890], dry[7560]);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn reset_legacy_uniform_timing_preserves_source_offset_and_undo() {
    let (mut engine, track, original) = fixture();
    let dry = pcm(&engine, track, 0, 10_000);
    engine.execute("track.elastic", &json!({"track": track, "algorithm": "rhythmic"})).unwrap();
    engine.execute("clip.elastic_properties", &json!({"clip": original.id, "ratio": 1.25})).unwrap();
    let stretched = engine.session().find_clip(original.id).unwrap().1.clone();
    assert_ne!(stretched, original);
    let reset = engine.execute("clip.reset_warp", &json!({"clip": original.id})).unwrap();
    assert_eq!(reset["anchors"], json!([]));
    assert_eq!(engine.session().find_clip(original.id).unwrap().1, &original);
    assert_eq!(pcm(&engine, track, 0, 10_000), dry);
    assert!(engine.undo());
    assert_eq!(engine.session().find_clip(original.id).unwrap().1, &stretched);
}

#[test]
fn preview_flags_only_the_out_of_range_segment_and_correction_keeps_the_other_side() {
    let (mut engine, track, clip) = fixture();
    engine.execute("track.elastic", &json!({"track": track, "algorithm": "polyphonic"})).unwrap();
    engine.execute("clip.warp_anchors", &json!({"clip": clip.id, "anchors": [600, 1900, 2900]})).unwrap();
    move_to(&mut engine, &clip, 150, 3925);
    let pinned = anchors(&mut engine, &clip);
    let before = engine.session_arc();
    let fixed_pcm = pcm(&engine, track, 3700, 6901);
    let planned = json!({"clip": clip.id, "source": 3996, "target": 7010});
    let preview = engine.execute("clip.warp_exterior_preview", &planned).unwrap();
    assert_eq!(preview["processor"], "Polyphonic");
    assert_eq!(preview["segments"][0]["supported"], true);
    assert_eq!(preview["segments"][1]["supported"], false);
    assert_eq!(preview["segments"][1]["source_start"], 3996);
    assert_eq!(preview["segments"][1]["source_end"], 4000);
    assert_eq!(preview["segments"][1]["start"], 7010);
    assert_eq!(preview["segments"][1]["end"], 7010);
    let failure = engine.execute("clip.warp_exterior", &planned).unwrap_err().to_string();
    assert!(failure.contains("samples 7010–7010") && failure.contains("Polyphonic supports 0.1–10×"), "{failure}");
    assert_eq!(engine.session(), before.as_ref());

    let corrected = json!({"clip": clip.id, "source": 3996, "target": 7037});
    let preview = engine.execute("clip.warp_exterior_preview", &corrected).unwrap();
    assert!(preview["segments"].as_array().unwrap().iter().all(|segment| segment["supported"] == true));
    engine.execute("clip.warp_exterior", &corrected).unwrap();
    assert_eq!(pcm(&engine, track, 3700, 6901), fixed_pcm);
    assert_eq!(anchors(&mut engine, &clip), pinned);
    assert_ne!(engine.session().find_clip(clip.id).unwrap().1.end(), before.find_clip(clip.id).unwrap().1.end());
    assert!(engine.undo());
    assert_eq!(engine.session(), before.as_ref());
}

#[test]
fn exterior_check_uses_the_selected_processor_limits() {
    let (mut engine, track, clip) = fixture();
    engine.execute("clip.warp_anchors", &json!({"clip": clip.id, "anchors": [600, 2900]})).unwrap();
    let proposal = json!({"clip": clip.id, "source": 3560, "target": 6950});
    let find = |engine: &mut Engine| engine.execute("clip.warp_exterior_preview", &proposal).unwrap();
    engine.execute("track.elastic", &json!({"track": track, "algorithm": "monophonic"})).unwrap();
    let monophonic = find(&mut engine);
    assert_eq!(monophonic["processor"], "Monophonic");
    assert_eq!(monophonic["segments"][0]["supported"], false);

    engine.execute("track.elastic", &json!({"track": track, "algorithm": "varispeed"})).unwrap();
    let varispeed = find(&mut engine);
    assert_eq!(varispeed["processor"], "Varispeed");
    assert_eq!(varispeed["segments"][0]["supported"], true);
    assert_eq!(varispeed["segments"][1]["supported"], true);
    engine.execute("clip.warp_exterior", &proposal).unwrap();
    assert_eq!(pcm(&engine, track, 6950, 6951)[0][0], 0.8);
}

#[test]
fn elastic_input_attenuates_the_actual_processor_input_and_keeps_gain_controls_editable() {
    let mut session = Session { bit_depth: BitDepthSetting::Float32, ..Default::default() };
    let sr = session.sample_rate.hz();
    let duration = 6400;
    let offset = 137;
    // Original near-clipping stereo fixture with unequal channels and audible input transients.
    let left = (0..offset + duration + 175)
        .map(|frame| {
            let gain = if frame % 1280 < 840 { 1.2 } else { 0.18 };
            (frame as f32 * 0.095).sin() * gain
        })
        .collect::<Vec<_>>();
    let raw = vec![left.clone(), left.iter().map(|sample| -0.72 * sample).collect()];
    let source = io::add_source(
        &mut session,
        "Generated near-clipping stretch input",
        craft_audio::AudioBuffer { sample_rate: sr, channels: raw.clone() },
        None,
        FileFormat::Wav,
    );
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Elastic input"));
    session.track_mut(track).unwrap().mixer.volume_db = -9.25;
    let mut original = Clip::audio(session.new_clip_id(), "Near clipping", source, offset as i64, 10_000, duration as i64);
    original.gain_db = -1.75;
    original.gain_env = vec![(0, -3.0), (3200, 1.0), (6399, -2.0)];
    soundcraft_engine::edit::place_clip(&mut session, track, original.clone());
    let mut engine = Engine::new(session);
    engine.execute("track.elastic", &json!({"track": track, "algorithm": "rhythmic"})).unwrap();
    engine.execute("clip.elastic_properties", &json!({"clip": original.id, "ratio": 1.25})).unwrap();
    let before = engine.session_arc();
    let loud = before.find_clip(original.id).unwrap().1;
    assert!(soundcraft_engine::edit::clip_has_elastic_render_over(&before, loud));

    engine.execute("clip.elastic_properties", &json!({"clip": original.id, "input_db": -8})).unwrap();
    let after = engine.session_arc();
    let clip = after.find_clip(original.id).unwrap().1;
    assert_eq!(clip.range(), loud.range());
    assert_eq!(clip.gain_db, original.gain_db);
    assert_eq!(clip.gain_env, original.gain_env);
    assert_eq!(after.track(track).unwrap().mixer.volume_db, -9.25);
    assert!(!soundcraft_engine::edit::clip_has_elastic_render_over(&after, clip));
    assert_eq!(soundcraft_engine::cmd::elastic_input_db(&after, original.id), -8.0);
    let attenuated = soundcraft_dsp::db_to_gain(-8.0);
    let input: Vec<Vec<f32>> =
        raw.iter().map(|channel| channel[offset..offset + duration].iter().map(|sample| sample * attenuated).collect()).collect();
    let expected = soundcraft_dsp::offline::stretch_rhythmic(&input, 1.25, sr as f32);
    let rendered = clip.source().unwrap();
    assert_ne!(rendered, loud.source().unwrap());
    assert_eq!(after.pool.get(rendered).unwrap().buffer.channels, expected);
    assert_eq!(after.pool.get(source).unwrap().buffer.channels, raw);
    let invalid = engine.execute("clip.elastic_properties", &json!({"clip": original.id, "input_db": 3})).unwrap_err();
    assert!(invalid.to_string().contains("between -60 and 0 dB"));
    assert_eq!(engine.session(), after.as_ref());
    assert!(engine.undo());
    assert_eq!(engine.session(), before.as_ref());
    assert!(engine.redo());
    assert_eq!(engine.session(), after.as_ref());

    let dir = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "soundcraft-elastic-input").unwrap();
    let path = dir.join("Elastic input.scraft");
    io::save_session(&mut engine, path.to_str().unwrap()).unwrap();
    let mut reopened = Engine::default();
    assert!(io::open_session(&mut reopened, path.to_str().unwrap()).unwrap().is_empty());
    let saved = reopened.session();
    let clip = saved.find_clip(original.id).unwrap().1;
    assert_eq!(soundcraft_engine::cmd::elastic_input_db(saved, original.id), -8.0);
    assert_eq!(saved.pool.get(rendered).unwrap().buffer.channels, expected);
    assert_eq!(clip.gain_env, original.gain_env);
    assert_eq!(saved.track(track).unwrap().mixer.volume_db, -9.25);
    assert!(!soundcraft_engine::edit::clip_has_elastic_render_over(saved, clip));
    reopened.execute("clip.reset_warp", &json!({"clip": original.id})).unwrap();
    assert_eq!(reopened.session().find_clip(original.id).unwrap().1, &original);
    assert_eq!(soundcraft_engine::cmd::elastic_input_db(reopened.session(), original.id), -8.0);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn elastic_input_before_varispeed_keeps_timing_and_can_be_cleared() {
    let (mut engine, track, clip) = fixture();
    engine.execute("clip.elastic_properties", &json!({"clip": clip.id, "ratio": 1.25})).unwrap();
    let unattenuated = pcm(&engine, track, clip.start, clip.end());
    let baseline_peak = unattenuated[0][750];
    assert_eq!(baseline_peak, 0.3);
    engine.execute("clip.elastic_properties", &json!({"clip": clip.id, "input_db": -6})).unwrap();
    let altered = engine.session().find_clip(clip.id).unwrap().1;
    assert_eq!(altered.range(), clip.range());
    assert_ne!(altered.source(), clip.source());
    let attenuated = pcm(&engine, track, clip.start, clip.end());
    assert_eq!(attenuated[0][750], baseline_peak * soundcraft_dsp::db_to_gain(-6.0));
    assert!(
        unattenuated
            .iter()
            .zip(attenuated)
            .all(|(dry, wet)| { dry.iter().zip(wet).all(|(dry, wet)| (wet - dry * soundcraft_dsp::db_to_gain(-6.0)).abs() < 1e-7) })
    );
    engine.execute("clip.elastic_properties", &json!({"clip": clip.id, "input_db": 0})).unwrap();
    let restored = engine.session().find_clip(clip.id).unwrap().1;
    assert_eq!(restored.source(), clip.source());
    assert_eq!(restored.stretch, 1.25);
    assert_eq!(pcm(&engine, track, clip.start, clip.end()), unattenuated);
}

#[test]
fn exterior_attenuation_is_applied_before_resampling_and_leaves_fixed_audio_intact() {
    let (mut engine, track, clip) = fixture();
    let dry = pcm(&engine, track, 4000, 8550);
    engine.execute("clip.warp_anchors", &json!({"clip": clip.id, "anchors": [600, 2900]})).unwrap();
    let before = engine.session_arc();
    engine.execute("clip.warp_exterior", &json!({"clip": clip.id, "source": 3560, "target": 7890, "input_db": -6})).unwrap();
    let wet = pcm(&engine, track, 4000, 8550);
    for (dry, wet) in dry.iter().zip(&wet) {
        assert_eq!(&dry[..=2900], &wet[..=2900]);
        assert_eq!(wet[3890], dry[3560] * soundcraft_dsp::db_to_gain(-6.0));
    }
    assert_eq!(soundcraft_engine::cmd::elastic_input_db(engine.session(), clip.id), -6.0);
    assert!(engine.undo());
    assert_eq!(engine.session(), before.as_ref());
}

#[test]
fn moving_live_elastic_audio_adapts_to_rendered_mode_then_keeps_standalone_pcm() {
    let mut session = Session { bit_depth: BitDepthSetting::Float32, ..Default::default() };
    let rate = session.sample_rate.hz();
    let duration = 7200;
    let offset = 123;
    let channels: Vec<Vec<f32>> =
        [0.6_f32, -0.3].map(|gain| (0..offset + duration + 300).map(|frame| (frame as f32 * 0.089).sin() * gain).collect()).into();
    let source = io::add_source(
        &mut session,
        "Synthetic stereo tone",
        craft_audio::AudioBuffer { sample_rate: rate, channels: channels.clone() },
        None,
        FileFormat::Wav,
    );
    let [live, rendered, ordinary] =
        ["Live", "Rendered", "Ordinary"].map(|name| session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some(name)));
    session.track_mut(live).unwrap().elastic = Some("varispeed".into());
    session.track_mut(rendered).unwrap().elastic = Some("monophonic".into());
    let mut clip = Clip::audio(session.new_clip_id(), "Transfer tone", source, offset as i64, 4200, duration as i64);
    clip.gain_env = vec![(0, -1.0), (5900, -2.0)];
    let id = clip.id;
    soundcraft_engine::edit::place_clip(&mut session, live, clip.clone());
    let mut engine = Engine::new(session);
    engine.execute("clip.conform_to_tempo", &json!({"clip": id, "source_bpm": 180})).unwrap();
    let live_document = engine.session_arc();
    let active = live_document.find_clip(id).unwrap().1;
    assert_eq!(active.stretch, 1.5);
    let span = active.range();
    let live_pcm = pcm(&engine, live, span.start, span.end);

    engine.execute("edit.move_clips", &json!({"clip": id, "track": rendered})).unwrap();
    let on_rendered = engine.session_arc();
    let (track, adapted) = on_rendered.find_clip(id).unwrap();
    assert_eq!(track, rendered);
    assert_eq!(adapted.range(), span);
    assert_eq!(adapted.gain_env, clip.gain_env);
    assert_eq!(adapted.stretch, 1.0);
    let input = channels.iter().map(|c| c[offset..offset + duration].to_vec()).collect::<Vec<_>>();
    let expected = soundcraft_dsp::offline::stretch_monophonic(&input, 1.5, rate as f32);
    let wet = adapted.source().unwrap();
    assert_ne!(wet, source);
    assert_eq!(on_rendered.pool.get(wet).unwrap().buffer.channels, expected);
    let rendered_pcm = pcm(&engine, rendered, span.start, span.end);
    assert_ne!(rendered_pcm, live_pcm);
    assert!(engine.undo());
    assert_eq!(engine.session(), live_document.as_ref());
    assert!(engine.redo());
    assert_eq!(engine.session(), on_rendered.as_ref());

    engine.execute("edit.move_clips", &json!({"clip": id, "track": ordinary})).unwrap();
    let (track, plain) = engine.session().find_clip(id).unwrap();
    assert_eq!(track, ordinary);
    assert_eq!(plain.range(), span);
    assert_eq!(plain.source(), Some(wet));
    assert!(plain.stretch == 1.0 && !soundcraft_engine::edit::clip_has_elastic_processing(engine.session(), plain));
    assert_eq!(pcm(&engine, ordinary, span.start, span.end), rendered_pcm);
    assert!(engine.undo());
    assert_eq!(engine.session(), on_rendered.as_ref());
    assert!(engine.redo());

    let dir = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "soundcraft-elastic-transfer").unwrap();
    let path = dir.join("Elastic transfer.scraft");
    io::save_session(&mut engine, path.to_str().unwrap()).unwrap();
    let mut reopened = Engine::default();
    assert!(io::open_session(&mut reopened, path.to_str().unwrap()).unwrap().is_empty());
    assert_eq!(reopened.session().pool.get(wet).unwrap().buffer.channels, expected);
    assert_eq!(pcm(&reopened, ordinary, span.start, span.end), rendered_pcm);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn processor_adaptation_keeps_modern_exterior_timing_and_undo() {
    let (mut engine, source, clip) = fixture();
    let destination = engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Rhythmic destination"));
    engine.execute("track.elastic", &json!({"track": source, "algorithm": "varispeed"})).unwrap();
    engine.execute("track.elastic", &json!({"track": destination, "algorithm": "rhythmic"})).unwrap();
    engine.execute("clip.warp_anchors", &json!({"clip": clip.id, "anchors": [600, 1900, 2900]})).unwrap();
    move_to(&mut engine, &clip, 150, 3925);
    move_to(&mut engine, &clip, 3560, 7890);
    let pins = anchors(&mut engine, &clip);
    let before = engine.session_arc();
    let from = before.find_clip(clip.id).unwrap().1;
    engine.execute("edit.move_clips", &json!({"clip": clip.id, "track": destination})).unwrap();
    let to = engine.session().find_clip(clip.id).unwrap().1;
    assert_eq!(to.range(), from.range());
    assert_ne!(to.source(), from.source());
    assert_eq!(anchors(&mut engine, &clip), pins);
    let channel = &pcm(&engine, destination, 3700, 8550)[0];
    assert_eq!(channel[3925 - 3700], 0.2);
    assert_eq!(channel[7890 - 3700], 0.8);
    assert!(engine.undo());
    assert_eq!(engine.session(), before.as_ref());
}
