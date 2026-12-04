use craft_audio::AudioBuffer;
use serde_json::json;
use soundcraft_engine::{Engine, TransportRequest, edit, io};
use soundcraft_model::{ChannelFormat, Clip, FileFormat, Session, TrackKind};

#[test]
fn offline_effect_audition_is_a_transport_request_without_a_session_edit() {
    let mut session = Session::default();
    let rate = session.sample_rate.hz();
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Audition test"));
    // Original synthetic audio with different channel values and a trimmed, gain-adjusted edit.
    let source_audio = vec![vec![0.4; 640], vec![0.2; 640]];
    let source = io::add_source(&mut session, "Generated stereo", AudioBuffer { sample_rate: rate, channels: source_audio }, None, FileFormat::Wav);
    let mut clip = Clip::audio(session.new_clip_id(), "Selected", source, 40, 1_500, 400);
    clip.gain_db = -6.0;
    let id = clip.id;
    edit::place_clip(&mut session, track, clip);
    let mut engine = Engine::new(session);
    engine.execute("edit.select", &json!({"clips": [id.0]})).unwrap();
    let before = engine.session_arc();
    let undo = engine.undo_history().len();
    let dry = soundcraft_mix::render_clips(engine.session(), track, before.find_clip(id).unwrap().1.range());
    engine.execute("audiosuite.preview", &json!({"process": "invert"})).unwrap();
    let [TransportRequest::OfflinePreview(audition)] = engine.transport_requests.as_slice() else {
        panic!("expected one audition request");
    };
    assert_eq!(audition.processed.sample_rate, rate);
    assert_eq!(audition.processed.frames(), dry[0].len());
    assert_eq!(audition.dry.channels, dry);
    for (wet, dry) in audition.processed.channels.iter().flatten().zip(dry.iter().flatten()) {
        assert!((wet + dry).abs() < 1e-6);
    }
    assert!(!audition.bypass);
    engine.transport_requests.clear();
    for bypass in [true, false] {
        engine.execute("audiosuite.preview_bypass", &json!({"value": bypass})).unwrap();
    }
    assert_eq!(engine.transport_requests, [TransportRequest::OfflinePreviewBypass(true), TransportRequest::OfflinePreviewBypass(false)]);
    engine.transport_requests.clear();
    engine.execute("audiosuite.stop_preview", &json!({})).unwrap();
    assert_eq!(engine.transport_requests, [TransportRequest::StopOfflinePreview]);
    assert_eq!(engine.undo_history().len(), undo);
    assert!(std::sync::Arc::ptr_eq(&engine.session_arc(), &before));
}

#[test]
fn reverse_offline_delay_places_the_echo_before_the_unchanged_source_impulse() {
    let mut session = Session::default();
    let rate = session.sample_rate.hz();
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Delay test"));
    let impulse = rate as usize / 8;
    let delay = rate as usize / 20;
    let mut signal = vec![vec![0.0; impulse * 2]; 2];
    signal[0][impulse] = 0.8;
    signal[1][impulse] = -0.4;
    let source =
        io::add_source(&mut session, "Generated impulses", AudioBuffer { sample_rate: rate, channels: signal.clone() }, None, FileFormat::Wav);
    let clip = Clip::audio(session.new_clip_id(), "Impulse", source, 0, 1_500, signal[0].len() as i64);
    let id = clip.id;
    edit::place_clip(&mut session, track, clip.clone());
    session.edit.selected_clips = vec![id];
    let mut engine = Engine::new(session);
    let dir = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "soundcraft-reverse-delay").unwrap();
    let document = dir.join("Reverse Delay.scraft");
    io::save_session(&mut engine, document.to_str().unwrap()).unwrap();
    let path = io::stored_path(&engine.session().source(source).unwrap().path, &document).unwrap();
    let source_bytes = std::fs::read(&path).unwrap();
    let before = engine.session_arc();
    let undo = engine.undo_history().len();
    let mut options = json!({"process": "mod_delay", "params": {"time": 50.0, "feedback": 0.0, "mix": 50.0}});
    engine.execute("audiosuite.process", &options).unwrap();
    let printed = engine.session().find_clip(id).unwrap().1.source().unwrap();
    let forward = &engine.session().pool.get(printed).unwrap().buffer.channels[0];
    assert!(forward[impulse + delay].abs() > 0.3);
    assert!(forward[..impulse].iter().all(|sample| sample.abs() < 1e-6));
    assert!(engine.undo());

    options["reverse_effect"] = json!(true);
    let invalid = json!({"process": "invert", "reverse_effect": true});
    assert!(engine.execute("audiosuite.process", &invalid).unwrap_err().to_string().contains("delay or reverb"));
    assert_eq!(engine.session(), before.as_ref());
    engine.execute("audiosuite.preview", &options).unwrap();
    let [TransportRequest::OfflinePreview(preview)] = engine.transport_requests.as_slice() else { panic!("expected an audition") };
    let audition = preview.processed.channels.clone();
    assert_eq!(preview.dry.channels, signal);
    engine.execute("audiosuite.process", &options).unwrap();
    let printed = engine.session().find_clip(id).unwrap().1;
    assert_eq!(printed.range(), clip.range());
    let wet = &engine.session().pool.get(printed.source().unwrap()).unwrap().buffer.channels;
    assert_eq!(*wet, audition);
    assert!(wet[0][impulse - delay] > 0.3 && wet[1][impulse - delay] < -0.15);
    assert!((wet[0][impulse] - 0.4).abs() < 1e-6);
    assert!(wet[0][impulse + 1..].iter().all(|sample| sample.abs() < 1e-6));
    assert_eq!(engine.session().pool.get(source).unwrap().buffer.channels, signal);
    assert_eq!(std::fs::read(path).unwrap(), source_bytes);
    assert_eq!(engine.undo_history().len(), undo + 1);
    assert!(engine.undo());
    assert_eq!(engine.session(), before.as_ref());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn whole_source_effect_keeps_the_trim_and_both_edges_reveal_processed_media_after_reopen() {
    let mut session = Session::default();
    let rate = session.sample_rate.hz();
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Source track"));
    let length = 2700;
    let signal: Vec<Vec<f32>> =
        [0.5, -0.25].into_iter().map(|level| (0..length).map(|sample| level * (1 + (sample % 27)) as f32 / 27.0).collect()).collect();
    let source =
        io::add_source(&mut session, "Generated patterned media", AudioBuffer { sample_rate: rate, channels: signal.clone() }, None, FileFormat::Wav);
    let clip = Clip::audio(session.new_clip_id(), "Middle edit", source, 700, 8_000, 600);
    let id = clip.id;
    edit::place_clip(&mut session, track, clip.clone());
    let mut engine = Engine::new(session);
    let before = engine.session_arc();
    let conflicting = json!({"process": "invert", "clip": id, "whole_source": true, "handle_seconds": 0.01});
    assert!(engine.execute("audiosuite.process", &conflicting).unwrap_err().to_string().contains("whole-source"));
    assert_eq!(engine.session(), before.as_ref());
    let options = json!({"process": "invert", "clip": id, "whole_source": true});
    engine.execute("audiosuite.process", &options).unwrap();
    let rendered = engine.session().find_clip(id).unwrap().1;
    let printed = rendered.source().unwrap();
    assert_eq!(rendered.range(), clip.range());
    assert_eq!(rendered.source_offset(), 700);
    assert_ne!(printed, source);
    assert_eq!(engine.undo_history().len(), 1);
    assert!(engine.undo());
    assert_eq!(engine.session(), before.as_ref());
    assert!(engine.redo());

    let dir = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "soundcraft-whole-source").unwrap();
    let doc = dir.join("Processed.scraft");
    io::save_session(&mut engine, doc.to_str().unwrap()).unwrap();
    let mut reopened = Engine::default();
    assert!(io::open_session(&mut reopened, doc.to_str().unwrap()).unwrap().is_empty());
    let printed_file = io::stored_path(&reopened.session().source(printed).unwrap().path, &doc).unwrap();
    let (_, rendered_file) = craft_audio::decode(&std::fs::read(printed_file).unwrap(), Some("wav")).unwrap();
    assert_eq!(rendered_file.frames(), length);
    let expanded = reopened.execute("edit.trim_clip", &json!({"clip": id, "start": 1, "end": 20_000})).unwrap();
    assert_eq!((expanded["start"].as_i64(), expanded["end"].as_i64()), (Some(7_300), Some(7_300 + length as i64)));
    let range = reopened.session().find_clip(id).unwrap().1.range();
    let expanded = soundcraft_mix::render_clips(reopened.session(), track, range);
    let expected: Vec<Vec<f32>> = signal.iter().map(|channel| channel.iter().map(|sample| -*sample).collect()).collect();
    assert_eq!(expanded, expected);
    assert_eq!(rendered_file.channels, expected);
    assert_eq!(reopened.session().pool.get(source).unwrap().buffer.channels, signal);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn selected_blank_time_keeps_a_real_delay_tail_without_replacing_the_next_clip() {
    use soundcraft_time::Range;

    let mut session = Session::default();
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Impulse and next clip"));
    let rate = session.sample_rate.hz();
    let length = rate as i64 / 50;
    let impulse = length / 2;
    let mut signal = vec![vec![0.0; length as usize]; 2];
    signal[0][impulse as usize] = 0.8;
    signal[1][impulse as usize] = -0.45;
    let media = io::add_source(&mut session, "Generated impulse", AudioBuffer { sample_rate: rate, channels: signal }, None, FileFormat::Wav);
    let clip = Clip::audio(session.new_clip_id(), "Short hit", media, 0, 1000, length);
    let id = clip.id;
    let next_start = clip.end() + rate as i64 / 2;
    edit::place_clip(&mut session, track, clip.clone());
    let unrelated = AudioBuffer { sample_rate: rate, channels: vec![vec![0.1; 800], vec![0.2; 800]] };
    let following = io::add_source(&mut session, "Generated following clip", unrelated, None, FileFormat::Wav);
    let next = Clip::audio(session.new_clip_id(), "Following clip", following, 0, next_start, 800);
    edit::place_clip(&mut session, track, next.clone());

    let mut engine = Engine::new(session);
    let before = engine.session_arc();
    // The extra selection beyond the gap must not cover the following unselected clip.
    let mut options = json!({
        "process": "mod_delay", "params": {"time": 250.0, "feedback": 40.0, "mix": 50.0},
        "clips": [id], "start": clip.start, "end": next.start + 100
    });
    engine.execute("audiosuite.process", &options).unwrap();
    assert_eq!(engine.session().find_clip(id).unwrap().1.length, length);
    assert!(engine.undo());
    options["retain_tails"] = json!(true);
    engine.execute("audiosuite.preview", &options).unwrap();
    let [TransportRequest::OfflinePreview(preview)] = engine.transport_requests.as_slice() else { panic!("expected a preview") };
    let audition = preview.processed.channels.clone();
    engine.execute("audiosuite.process", &options).unwrap();

    let wet = engine.session().find_clip(id).unwrap().1;
    assert_eq!(wet.start, clip.start);
    assert!(wet.end() > clip.end());
    assert!(wet.end() <= next.start);
    assert_eq!(engine.session().find_clip(next.id).unwrap().1, &next);
    let rendered = &engine.session().pool.get(wet.source().unwrap()).unwrap().buffer.channels;
    let echo = (impulse + rate as i64 / 4) as usize;
    assert!(rendered[0][echo] > 0.25 && rendered[1][echo] < -0.15);
    assert_eq!(*rendered, audition);
    let following_pcm = soundcraft_mix::render_clips(engine.session(), track, Range::new(next_start, next.end()));
    assert_eq!(following_pcm[0], vec![0.1; 800]);
    assert_eq!(following_pcm[1], vec![0.2; 800]);
    assert_eq!(engine.undo_history().len(), 1);
    assert!(engine.undo());
    assert_eq!(engine.session(), before.as_ref());
}

#[test]
fn offline_gain_retains_editable_clip_gain_and_applies_it_once_after_reopen() {
    let mut session = Session::default();
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Gain envelope"));
    let rate = session.sample_rate.hz();
    let pcm = AudioBuffer { sample_rate: rate, channels: vec![vec![0.5; 640], vec![-0.375; 640]] };
    let source = io::add_source(&mut session, "Generated stereo constant", pcm.clone(), None, FileFormat::Wav);
    let mut clip = Clip::audio(session.new_clip_id(), "Gain edit", source, 0, 8_000, 640);
    clip.gain_db = -7.0;
    clip.gain_env = vec![(0, 4.0), (192, -11.0), (448, -2.0)];
    let id = clip.id;
    edit::place_clip(&mut session, track, clip.clone());
    let mut engine = Engine::new(session);
    let before = engine.session_arc();
    let mut options = json!({"process": "gain", "params": {"db": -6.0}, "clip": id});
    engine.execute("audiosuite.process", &options).unwrap();
    let default = engine.session().find_clip(id).unwrap().1;
    assert_eq!(default.gain_db, 0.0);
    assert!(default.gain_env.is_empty());
    let bare_effect = engine.session().pool.get(default.source().unwrap()).unwrap().buffer.channels.clone();
    assert!((bare_effect[0][250] - 0.5 * 10.0_f32.powf(-6.0 / 20.0)).abs() < 1e-6);
    assert!(engine.undo());

    options["preserve_clip_gain"] = json!(true);
    engine.execute("audiosuite.preview", &options).unwrap();
    let [TransportRequest::OfflinePreview(audition)] = engine.transport_requests.as_slice() else { panic!("expected an audition") };
    let preview = audition.processed.channels.clone();
    engine.execute("audiosuite.process", &options).unwrap();
    let wet = engine.session().find_clip(id).unwrap().1;
    assert_eq!(wet.gain_db, clip.gain_db);
    assert_eq!(wet.gain_env, clip.gain_env);
    assert_eq!(engine.session().pool.get(wet.source().unwrap()).unwrap().buffer.channels, bare_effect);
    let rendered = soundcraft_mix::render_clips(engine.session(), track, clip.range());
    let dry = soundcraft_mix::render_clips(&before, track, clip.range());
    assert_eq!(rendered, preview);
    assert!((rendered[0][32] - rendered[0][192]).abs() > 0.04);
    let scale = 10.0_f32.powf(-6.0 / 20.0);
    assert!(rendered.iter().flatten().zip(dry.iter().flatten()).all(|(wet, dry)| (wet - dry * scale).abs() < 1e-6));
    assert_eq!(engine.undo_history().len(), 1);
    assert!(engine.undo());
    assert_eq!(engine.session(), before.as_ref());
    assert!(engine.redo());

    let dir = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "soundcraft-editable-offline-gain").unwrap();
    let document = dir.join("Gain.scraft");
    io::save_session(&mut engine, document.to_str().unwrap()).unwrap();
    let mut reopened = Engine::default();
    assert!(io::open_session(&mut reopened, document.to_str().unwrap()).unwrap().is_empty());
    let saved = reopened.session().find_clip(id).unwrap().1;
    assert_eq!(saved.gain_db, clip.gain_db);
    assert_eq!(saved.gain_env, clip.gain_env);
    assert_eq!(soundcraft_mix::render_clips(reopened.session(), track, clip.range()), rendered);
    let original = &reopened.session().pool.get(source).unwrap().buffer;
    assert_eq!(original.channels, pcm.channels);
    assert_eq!(original.sample_rate, pcm.sample_rate);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn stereo_pair_delay_routes_repeats_to_aligned_mono_files_and_reopens_portably() {
    use soundcraft_time::Range;

    let mut session = Session::default();
    let rate = session.sample_rate.hz();
    let period = rate as usize / 20;
    let impulse = period / 8;
    let range = Range::new(10_000, 10_000 + (period * 4) as i64);
    let left = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Left mono"));
    let right = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Right mono"));
    let untouched = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Unselected stereo"));
    let mut signal = vec![0.0; range.len() as usize];
    signal[impulse] = 0.8;
    let source = io::add_source(&mut session, "Generated impulse", AudioBuffer { sample_rate: rate, channels: vec![signal] }, None, FileFormat::Wav);
    let left_input = Clip::audio(session.new_clip_id(), "Left input", source, 0, range.start, range.len());
    edit::place_clip(&mut session, left, left_input);
    let extra = AudioBuffer { sample_rate: rate, channels: vec![vec![0.125; 200], vec![-0.25; 200]] };
    let extra = io::add_source(&mut session, "Generated unselected audio", extra, None, FileFormat::Wav);
    let unrelated = Clip::audio(session.new_clip_id(), "Do not process", extra, 0, range.start, 200);
    edit::place_clip(&mut session, untouched, unrelated);
    let outside = Clip::audio(session.new_clip_id(), "After the selection", source, 0, range.end, 64);
    edit::place_clip(&mut session, right, outside.clone());
    let mut engine = Engine::new(session);
    let before = engine.session_arc();
    let mut options = json!({
        "stereo_pair": true, "start": range.start, "end": range.end, "tracks": [left, untouched], "process": "mod_delay",
        "params": {"time": 50.0, "feedback": 50.0, "mix": 100.0, "crossfeed": 100.0}
    });
    assert!(engine.execute("audiosuite.process", &options).unwrap_err().to_string().contains("two mono audio tracks"));
    assert_eq!(engine.session(), before.as_ref());
    assert!(engine.undo_history().is_empty());

    options["tracks"] = json!([left, right]);
    engine.execute("audiosuite.preview", &options).unwrap();
    let [TransportRequest::OfflinePreview(preview)] = engine.transport_requests.as_slice() else { panic!("expected an audition") };
    assert!(preview.dry.channels[0][impulse] > 0.75);
    assert!(preview.dry.channels[1].iter().all(|&sample| sample == 0.0));
    let audition = preview.processed.channels.clone();
    let result = engine.execute("audiosuite.process", &options).unwrap();
    assert_eq!(result["tracks"], json!([left, right]));
    let [dry_first, crossfed] = audition.as_slice() else { panic!("expected stereo audition") };
    assert!(dry_first[impulse + period] > 0.5);
    assert!(crossfed[..impulse + 2 * period].iter().all(|x| x.abs() < 1e-6));
    assert!(crossfed[impulse + 2 * period] > 0.20);
    assert!(dry_first[impulse + 2 * period].abs() < 1e-6);
    assert_eq!(engine.session().track(untouched), before.track(untouched));
    assert_eq!(engine.session().find_clip(outside.id).unwrap().1, &outside);
    assert_eq!(engine.undo_history().len(), 1);
    assert!(engine.undo());
    assert_eq!(engine.session(), before.as_ref());
    assert!(engine.redo());

    let temporary = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "soundcraft-paired-delay").unwrap();
    let root = temporary.join("Studio");
    let document = root.join("Paired.scraft");
    io::save_session(&mut engine, document.to_str().unwrap()).unwrap();
    let moved = temporary.join("Moved Studio");
    std::fs::rename(root, &moved).unwrap();
    let document = moved.join("Paired.scraft");
    let mut reopened = Engine::default();
    assert!(io::open_session(&mut reopened, document.to_str().unwrap()).unwrap().is_empty());
    for (track, expected) in [left, right].into_iter().zip(audition) {
        let s = reopened.session();
        let clip = s.track(track).unwrap().clips().first().unwrap();
        assert_eq!(clip.range(), range);
        let source = s.source(clip.source().unwrap()).unwrap();
        let path = io::stored_path(&source.path, &document).unwrap();
        assert!(path.starts_with(&moved));
        let (_, file) = craft_audio::decode(&std::fs::read(path).unwrap(), Some("wav")).unwrap();
        assert_eq!(file.channels, [expected]);
    }
    assert_eq!(reopened.session().find_clip(outside.id).unwrap().1, &outside);
    std::fs::remove_dir_all(temporary).unwrap();
}

#[test]
fn offline_all_occurrences_shares_one_render_across_playlists_and_keeps_other_offsets() {
    use soundcraft_model::Playlist;

    let mut session = Session::default();
    let rate = session.sample_rate.hz();
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Repeated source"));
    let signal: Vec<Vec<f32>> = [0.65, -0.25].into_iter().map(|level| (0..4096).map(|frame| level * (frame % 31) as f32 / 32.0).collect()).collect();
    let source =
        io::add_source(&mut session, "Generated pattern", AudioBuffer { sample_rate: rate, channels: signal.clone() }, None, FileFormat::Wav);
    let first = Clip::audio(session.new_clip_id(), "Chosen range", source, 700, 1200, 300);
    let mut alternate = Clip::audio(session.new_clip_id(), "Alternate take use", source, 700, 6200, 300);
    alternate.gain_db = -8.0;
    alternate.time_locked = true;
    let distinct = Clip::audio(session.new_clip_id(), "Same file, different range", source, 1670, 3100, 300);
    edit::place_clip(&mut session, track, first.clone());
    edit::place_clip(&mut session, track, distinct.clone());
    session.track_mut(track).unwrap().playlists.push(Playlist { name: "Alternate".into(), clips: vec![alternate.clone()] });
    session.edit.selected_clips = vec![first.id];
    let mut engine = Engine::new(session);
    let before = engine.session_arc();
    engine.execute("audiosuite.process", &json!({"process": "invert", "clip": first.id})).unwrap();
    assert_ne!(engine.session().find_clip(first.id).unwrap().1.source(), Some(source));
    assert_eq!(engine.session().track(track).unwrap().playlists[1].clips, [alternate.clone()]);
    assert_eq!(engine.session().find_clip(distinct.id).unwrap().1, &distinct);
    assert!(engine.undo());

    let options = json!({"process": "invert", "clips": [first.id, alternate.id], "all_occurrences": true});
    engine.execute("audiosuite.preview", &options).unwrap();
    let [TransportRequest::OfflinePreview(preview)] = engine.transport_requests.as_slice() else { panic!("expected an audition") };
    let audition = preview.processed.channels.clone();
    let result = engine.execute("audiosuite.process", &options).unwrap();
    assert_eq!(result["processed"], 2);
    assert_eq!(result["sources"].as_array().unwrap().len(), 1);
    assert_eq!(engine.session().sources.len(), before.sources.len() + 1);
    let shared = engine.session().find_clip(first.id).unwrap().1.source().unwrap();
    assert_ne!(shared, source);
    let changed_alt = &engine.session().track(track).unwrap().playlists[1].clips[0];
    assert_eq!(changed_alt.source(), Some(shared));
    assert_eq!(changed_alt.range(), alternate.range());
    assert_eq!(changed_alt.gain_db, alternate.gain_db);
    assert!(changed_alt.time_locked);
    assert_eq!(engine.session().find_clip(distinct.id).unwrap().1, &distinct);
    let expected: Vec<Vec<f32>> = signal.iter().map(|channel| channel[700..1000].iter().map(|sample| -*sample).collect()).collect();
    assert_eq!(engine.session().pool.get(shared).unwrap().buffer.channels, expected);
    assert_eq!(audition, expected);
    assert_eq!(engine.undo_history().len(), 1);
    assert!(engine.undo());
    assert_eq!(engine.session(), before.as_ref());
    assert!(engine.redo());

    let temp = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "soundcraft-every-occurrence").unwrap();
    let doc = temp.join("Occurrences.scraft");
    io::save_session(&mut engine, doc.to_str().unwrap()).unwrap();
    let mut reopened = Engine::default();
    assert!(io::open_session(&mut reopened, doc.to_str().unwrap()).unwrap().is_empty());
    assert_eq!(reopened.session().track(track).unwrap().playlists[1].clips[0].source(), Some(shared));
    let printed = io::stored_path(&reopened.session().source(shared).unwrap().path, &doc).unwrap();
    let (_, pcm) = craft_audio::decode(&std::fs::read(printed).unwrap(), Some("wav")).unwrap();
    assert_eq!(pcm.channels, expected);
    assert_eq!(std::fs::read_dir(temp.join("Audio Files")).unwrap().count(), 2);
    std::fs::remove_dir_all(temp).unwrap();
}

#[test]
fn reordering_clip_eq_and_dynamics_changes_measured_playback_and_the_reopened_render() {
    use soundcraft_mix::ClipEffectOrder;
    use std::f32::consts::TAU;

    let mut session = Session::default();
    let rate = session.sample_rate.hz();
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Two-tone signal"));
    let sweep: Vec<_> = (0..rate)
        .map(|frame| {
            let t = frame as f32 / rate as f32;
            0.065 * (TAU * 200.0 * t).sin() + 0.03 * (TAU * 3200.0 * t).sin()
        })
        .collect();
    let pcm = AudioBuffer { sample_rate: rate, channels: vec![sweep.clone(), sweep] };
    let source = io::add_source(&mut session, "Generated tone pair", pcm, None, FileFormat::Wav);
    let clip = Clip::audio(session.new_clip_id(), "Clip with EQ and compression", source, 0, 0, i64::from(rate));
    let id = clip.id;
    let range = clip.range();
    edit::place_clip(&mut session, track, clip);
    let mut engine = Engine::new(session);
    engine
        .execute(
            "clip.effects_set",
            &json!({"clip": id, "params": {
                "eq.low_shelf_freq": 800.0, "eq.low_shelf_gain": 18.0, "comp.threshold": -18.0, "comp.ratio": 8.0,
                "comp.attack": 0.5, "comp.release": 90.0, "comp.knee": 0.0
            }}),
        )
        .unwrap();
    let eq_first = engine.session_arc();
    let invalid = json!({"clip": id, "order": ["eq", "eq", "output_gain"]});
    assert!(engine.execute("clip.effects_order", &invalid).is_err());
    assert_eq!(engine.session(), eq_first.as_ref());
    let command = json!({"clip": id, "order": ["dynamics", "eq", "output_gain"]});
    engine.execute("clip.effects_order", &command).unwrap();
    let dynamics_first = engine.session_arc();

    let frequencies = |channel: &[f32]| {
        [200.0, 3200.0].map(|freq| {
            let steady = &channel[(rate / 2) as usize..];
            let (cosine, sine) = steady.iter().enumerate().fold((0.0, 0.0), |(cosine, sine), (frame, &sample)| {
                let phase = TAU * freq * frame as f32 / rate as f32;
                (cosine + sample * phase.cos(), sine + sample * phase.sin())
            });
            2.0 * cosine.hypot(sine) / steady.len() as f32
        })
    };
    let play_eq_first = soundcraft_mix::render_range(&eq_first, range, 256);
    let play_dyn_first = soundcraft_mix::render_range(&dynamics_first, range, 256);
    let baked_eq_first = soundcraft_mix::render_clips(&eq_first, track, range);
    let baked_dyn_first = soundcraft_mix::render_clips(&dynamics_first, track, range);
    for (eq_first, dyn_first) in [(&play_eq_first[0], &play_dyn_first[0]), (&baked_eq_first[0], &baked_dyn_first[0])] {
        let eq_first = frequencies(eq_first);
        let dyn_first = frequencies(dyn_first);
        assert!(dyn_first[0] > eq_first[0] * 1.5, "bass amplitudes {eq_first:?} and {dyn_first:?}");
        assert!(dyn_first[1] > eq_first[1] * 1.4, "high tone amplitudes {eq_first:?} and {dyn_first:?}");
    }
    for (live, offline) in frequencies(&play_dyn_first[0]).into_iter().zip(frequencies(&baked_dyn_first[0])) {
        assert!((live - offline).abs() < 0.005);
    }
    assert!(engine.undo());
    assert_eq!(engine.session(), eq_first.as_ref());
    assert!(engine.redo());

    let dir = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "soundcraft-clip-effect-order").unwrap();
    let doc = dir.join("Tones.scraft");
    io::save_session(&mut engine, doc.to_str().unwrap()).unwrap();
    let mut reopened = Engine::default();
    assert!(io::open_session(&mut reopened, doc.to_str().unwrap()).unwrap().is_empty());
    assert_eq!(ClipEffectOrder::of(reopened.session(), id), ClipEffectOrder::from_ids(["dynamics", "eq", "output_gain"]).unwrap());
    assert_eq!(soundcraft_mix::render_range(reopened.session(), range, 256), play_dyn_first);
    reopened.execute("clip.effects_render", &json!({"clip": id})).unwrap();
    let media = reopened.session().find_clip(id).unwrap().1.source().unwrap();
    assert_eq!(reopened.session().pool.get(media).unwrap().buffer.channels, baked_dyn_first);
    assert_eq!(ClipEffectOrder::of(reopened.session(), id), ClipEffectOrder::default());
    std::fs::remove_dir_all(dir).unwrap();
}
