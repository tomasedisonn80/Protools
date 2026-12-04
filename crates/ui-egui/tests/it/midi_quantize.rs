//! The MIDI Editor's Quantize button snaps to the grid the editor shows.
use egui::{accesskit::Role, vec2};
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_ui_egui::{Services, SoundApp};

fn quantize_on(grid: &str, strength: Option<f64>, roll_grid: Option<&str>) -> i64 {
    let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
    app.run("track.new", json!({"name": "Grid Check", "kind": "midi"})).unwrap();
    let clip = app.run("midi.new_clip", json!({"track": "Grid Check", "start": 0, "end": 96_000})).unwrap()["clip"].clone();
    app.run("midi.note_add", json!({"clip": clip, "pitch": 60, "start_ticks": 300, "length_ticks": 240})).unwrap();
    app.run("edit.select", json!({"clips": [clip]})).unwrap();
    app.run("view.grid", json!({"value": grid})).unwrap();
    app.ui.show_midi_editor = true;
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1600.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(5);
    let timeline_grid = h.state().engine.session().edit.grid;
    if let Some(roll_grid) = roll_grid {
        h.get_by_role_and_label(Role::ComboBox, "Piano roll grid").click();
        h.run_steps(3);
        h.get_by_label(roll_grid).click();
        h.run_steps(3);
        h.state_mut().ui.show_midi_editor = false;
        h.run_steps(3);
        h.state_mut().ui.show_midi_editor = true;
        h.run_steps(3);
    }
    if let Some(strength) = strength {
        h.get_by_role_and_label(Role::SpinButton, "Quantize strength").set_value_accesskit(strength);
        h.run_steps(2);
    }
    h.get_by_label("Quantize").click();
    h.run_steps(3);
    assert_eq!(h.state().engine.session().edit.grid, timeline_grid);
    let notes = h.state_mut().run("midi.notes", json!({"clip": clip})).unwrap();
    assert_eq!(notes["notes"][0]["length"], 240, "{notes}");
    notes["notes"][0]["start"].as_i64().unwrap()
}

#[test]
fn quantize_follows_a_quarter_note_grid() {
    assert_eq!(quantize_on("1/4", None, None), 0);
}

#[test]
fn quantize_follows_a_sixteenth_note_grid() {
    assert_eq!(quantize_on("1/16", None, None), 240);
}

#[test]
fn toolbar_strength_scales_the_note_onset_correction() {
    let full = quantize_on("1/16", Some(100.0), None);
    let half = quantize_on("1/16", Some(50.0), None);
    assert_eq!(300 - half, (300 - full) / 2);
    assert!(full < half);
}

#[test]
fn the_roll_keeps_its_own_grid_when_reopened() {
    let eighth = quantize_on("1/8", None, None);
    let local_sixteenth = quantize_on("1/8", None, Some("1/16 note"));
    assert_eq!(local_sixteenth, quantize_on("1/16", None, None));
    assert_ne!(local_sixteenth, eighth);
}

fn midi_operations_fixture(notes: &[(u8, i64)], grid: &str) -> (Harness<'static, SoundApp>, serde_json::Value) {
    let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
    app.run("track.new", json!({"name": "Grid Check", "kind": "midi"})).unwrap();
    let clip = app.run("midi.new_clip", json!({"track": "Grid Check", "start": 0, "end": 96_000})).unwrap()["clip"].clone();
    for &(pitch, start) in notes {
        app.run("midi.note_add", json!({"clip": clip, "pitch": pitch, "start_ticks": start, "length_ticks": 120})).unwrap();
    }
    app.run("edit.select", json!({"clips": [clip]})).unwrap();
    app.ui.show_midi_ops = true;
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1600.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(5);
    if grid != "1/16" {
        h.get_by_role_and_label(Role::ComboBox, "Grid").click();
        h.run_steps(3);
        h.get_by_label(grid).click();
        h.run_steps(3);
    }
    (h, clip)
}

#[test]
fn midi_operations_quantize_shifts_the_half_note_grid_by_a_quarter() {
    let (mut h, clip) = midi_operations_fixture(&[(60, 910), (61, 2810)], "1/2");
    let read = |h: &mut Harness<'_, SoundApp>| h.state_mut().run("midi.notes", json!({"clip": clip})).unwrap();
    let original = read(&mut h);
    for (offset, expected_starts) in [(960.0, [960, 2880]), (0.0, [0, 1920])] {
        h.get_by_role_and_label(Role::SpinButton, "Grid offset (ticks)").set_value_accesskit(offset);
        h.run_steps(2);
        h.get_by_label("Apply").click();
        h.run_steps(3);
        let mut expected = original.clone();
        for (note, start) in expected["notes"].as_array_mut().unwrap().iter_mut().zip(expected_starts) {
            note["start"] = json!(start);
        }
        assert_eq!(read(&mut h), expected);
        h.state_mut().run("edit.undo", json!({})).unwrap();
        assert_eq!(read(&mut h), original);
    }
}

#[test]
fn midi_operations_quantize_include_and_exclude_windows_select_near_or_far_notes() {
    let (mut h, clip) = midi_operations_fixture(&[(60, 900), (61, 1670)], "1/4");
    let read = |h: &mut Harness<'_, SoundApp>| h.state_mut().run("midi.notes", json!({"clip": clip})).unwrap();
    let original = read(&mut h);
    for (include, exclude, expected_starts) in [(100.0, 0.0, [960, 1920]), (25.0, 0.0, [960, 1670]), (100.0, 25.0, [900, 1920])] {
        h.get_by_role_and_label(Role::SpinButton, "Include within (% of half grid)").set_value_accesskit(include);
        h.get_by_role_and_label(Role::SpinButton, "Exclude within (% of half grid)").set_value_accesskit(exclude);
        h.run_steps(2);
        h.get_by_label("Apply").click();
        h.run_steps(3);
        let mut expected = original.clone();
        for (note, start) in expected["notes"].as_array_mut().unwrap().iter_mut().zip(expected_starts) {
            note["start"] = json!(start);
        }
        assert_eq!(read(&mut h), expected);
        h.state_mut().run("edit.undo", json!({})).unwrap();
        assert_eq!(read(&mut h), original);
    }
}

#[test]
fn midi_operations_quantize_note_releases_keeps_attacks_and_positive_lengths() {
    let (mut h, clip) = midi_operations_fixture(&[(60, 5), (61, 800)], "1/4");
    let read = |h: &mut Harness<'_, SoundApp>| h.state_mut().run("midi.notes", json!({"clip": clip})).unwrap();
    let original = read(&mut h);
    h.get_by_role_and_label(Role::RadioButton, "Note releases").click();
    h.run_steps(2);
    h.get_by_label("Apply").click();
    h.run_steps(3);

    let mut expected = original.clone();
    expected["notes"][0]["length"] = json!(1);
    expected["notes"][1]["length"] = json!(160);
    assert_eq!(read(&mut h), expected);
    h.state_mut().run("edit.undo", json!({})).unwrap();
    assert_eq!(read(&mut h), original);
}

#[test]
fn midi_operations_quantize_applies_bounded_deterministic_timing_variation() {
    let (mut h, clip) = midi_operations_fixture(&[(60, 230), (61, 470), (62, 715)], "1/16");
    let read = |h: &mut Harness<'_, SoundApp>| h.state_mut().run("midi.notes", json!({"clip": clip})).unwrap();
    let original = read(&mut h);
    for (range, expected_starts) in [(0.0, [240, 480, 720]), (25.0, [256, 451, 699]), (25.0, [256, 451, 699])] {
        h.get_by_role_and_label(Role::SpinButton, "Randomize timing (% of half grid)").set_value_accesskit(range);
        h.run_steps(2);
        h.get_by_label("Apply").click();
        h.run_steps(3);
        let mut expected = original.clone();
        for (note, start) in expected["notes"].as_array_mut().unwrap().iter_mut().zip(expected_starts) {
            note["start"] = json!(start);
        }
        assert_eq!(read(&mut h), expected);
        h.state_mut().run("edit.undo", json!({})).unwrap();
        assert_eq!(read(&mut h), original);
    }
}

#[test]
fn audio_quantize_moves_half_the_sample_distance_and_respects_the_exclusion_window() {
    use soundcraft_model::{ChannelFormat, Clip, FileFormat, Session, TrackKind};

    let mut session = Session::default();
    session.tempo.set_tempo(0, 120.0).unwrap();
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Rhythm fixture"));
    let pcm: Vec<f32> = (0..4096).map(|i| if i % 4 == 1 { -0.25 } else { 0.125 }).collect();
    let source = soundcraft_engine::io::add_source(
        &mut session,
        "Generated pattern",
        craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![pcm.clone()] },
        None,
        FileFormat::Wav,
    );
    let late = Clip::audio(session.new_clip_id(), "Thirty milliseconds late", source, 63, 24_000 + 1_440, 1800);
    let close = Clip::audio(session.new_clip_id(), "One sample inside exclusion", source, 222, 48_000 + 1_199, 1700);
    for clip in [&late, &close] {
        soundcraft_engine::edit::place_clip(&mut session, track, clip.clone());
    }
    let mut app = SoundApp::new(soundcraft_engine::Engine::new(session), None, Services::default());
    app.run("edit.select", json!({"clips": [late.id.0, close.id.0]})).unwrap();
    app.run("window.midi_ops", json!({"value": true})).unwrap();
    let before = app.engine.session_arc();
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1600.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(4);
    h.get_by_role_and_label(Role::ComboBox, "Grid").click();
    h.run_steps(3);
    h.get_by_label("1/4").click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::CheckBox, "Include audio clip starts").click();
    h.get_by_role_and_label(Role::Slider, "Strength %").set_value_accesskit(50.0);
    h.get_by_role_and_label(Role::SpinButton, "Exclude within (% of half grid)").set_value_accesskit(10.0);
    h.run_steps(3);
    h.get_by_label("Apply").click();
    h.run_steps(3);
    let after = h.state().engine.session();
    let moved = after.find_clip(late.id).unwrap().1;
    assert_eq!(moved.start, 24_000 + 720);
    assert_eq!(moved.source_offset(), late.source_offset());
    assert_eq!(moved.length, late.length);
    assert_eq!(after.find_clip(close.id).unwrap().1, &close);
    assert_eq!(after.pool.get(source).unwrap().buffer.channels[0], pcm);

    h.state_mut().run("edit.undo", json!({})).unwrap();
    assert_eq!(*h.state().engine.session(), *before);
}

#[test]
fn one_mixed_quantize_aligns_audio_starts_and_selected_midi_attacks_with_one_undo() {
    use soundcraft_model::{ChannelFormat, Clip, ClipId, FileFormat, TrackKind};
    use soundcraft_ui_egui::midi_editor::NoteRef;

    let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
    let session = app.engine.session_mut();
    let tick = |tick| session.tempo.tick_to_samples(tick, session.sample_rate);
    let (audio_at, midi_at, aligned) = (tick(900), tick(100), tick(960));
    let stereo = craft_audio::AudioBuffer { sample_rate: session.sample_rate.hz(), channels: vec![vec![0.2; 8192], vec![-0.4; 8192]] };
    let source = soundcraft_engine::io::add_source(session, "Mixed source.wav", stereo, None, FileFormat::Wav);
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Audio take"));
    let audio = session.new_clip_id();
    let original_audio = Clip::audio(audio, "Off-grid audio", source, 20, audio_at, 3000);
    session.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(original_audio.clone());
    app.run("track.new", json!({"name": "MIDI take", "kind": "midi"})).unwrap();
    let midi = app.run("midi.new_clip", json!({"track": "MIDI take", "start": midi_at, "end": 96_000})).unwrap()["clip"].as_u64().unwrap();
    for (pitch, start) in [(62, 810), (65, 1120)] {
        app.run("midi.note_add", json!({"clip": midi, "pitch": pitch, "start_ticks": start, "length_ticks": 180, "velocity": 84})).unwrap();
    }
    app.run("edit.select", json!({"clips": [audio.0, midi]})).unwrap();
    let before = app.engine.session().clone();
    let original_notes = app.run("midi.notes", json!({"clip": midi})).unwrap();
    app.ui.show_midi_ops = true;
    app.ui.show_midi_editor = true;
    app.midi.selected = vec![NoteRef { clip: ClipId(midi), index: 0 }];
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1600.0, 1000.0)).build_ui_state(
            |ui, app| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(5);
    h.get_by_role_and_label(Role::ComboBox, "Grid").click();
    h.run_steps(3);
    h.get_by_label("1/4").click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::CheckBox, "Include audio clip starts").click();
    h.run_steps(2);
    h.get_by_label("Apply").click();
    h.run_steps(3);

    let app = h.state_mut();
    let mut expected_notes = original_notes;
    expected_notes["notes"][0]["start"] = json!(860);
    assert_eq!(app.run("midi.notes", json!({"clip": midi})).unwrap(), expected_notes);
    let mut expected_audio = original_audio;
    expected_audio.start = aligned;
    assert_eq!(*app.engine.session().find_clip(audio).unwrap().1, expected_audio);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(*app.engine.session(), before);
}

#[test]
fn a_saved_groove_moves_three_rendered_audio_attacks_without_rewriting_pcm() {
    use soundcraft_model::{ChannelFormat, Clip, FileFormat, Session, TrackKind};
    use soundcraft_time::Range;

    let mut session = Session::default();
    session.tempo.set_tempo(0, 120.0).unwrap();
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Groove attacks"));
    let hits = [(24_087, 96, 100, 0.5), (48_017, 167, 3_000, 0.625), (72_123, 223, 6_000, 0.75)];
    let mut pcm = vec![0.0; 8192];
    for (_, sync, source_start, level) in hits {
        pcm[(source_start + sync) as usize] = level;
    }
    let source = soundcraft_engine::io::add_source(
        &mut session,
        "Generated accents",
        craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![pcm.clone()] },
        None,
        FileFormat::Wav,
    );
    let mut clips = Vec::new();
    for (attack, sync, source_start, _) in hits {
        let mut clip = Clip::audio(session.new_clip_id(), "Sync-anchored attack", source, source_start, attack - sync, 1200);
        clip.sync_point = sync;
        clips.push(clip.clone());
        soundcraft_engine::edit::place_clip(&mut session, track, clip);
    }

    let mut engine = soundcraft_engine::Engine::new(session);
    engine.execute("track.new", &json!({"name": "Groove template", "kind": "midi"})).unwrap();
    let template = engine.execute("midi.new_clip", &json!({"track": "Groove template", "start": 0, "end": 96_000})).unwrap()["clip"].clone();
    for (pitch, start) in [(60, 997), (62, 1897), (64, 2971)] {
        engine.execute("midi.note_add", &json!({"clip": template, "pitch": pitch, "start_ticks": start, "length_ticks": 100})).unwrap();
    }
    engine.execute("event.groove_extract", &json!({"clip": template, "grid": "1/4", "name": "Staggered attacks"})).unwrap();
    let (document, _) = soundcraft_engine::io::session_bundle(engine.session()).unwrap();
    soundcraft_engine::io::open_session_bytes(&mut engine, "Attacks.scraftz", &document).unwrap();

    let render_attacks = |session: &Session| {
        soundcraft_mix::render_clips(session, track, Range::new(0, 96_000))[0]
            .iter()
            .enumerate()
            .filter_map(|(sample, &value)| (value.abs() > 0.2).then_some((sample as i64, value)))
            .collect::<Vec<_>>()
    };
    let mut app = SoundApp::new(engine, None, Services::default());
    app.run("edit.select", json!({"clips": clips.iter().map(|clip| clip.id.0).collect::<Vec<_>>()})).unwrap();
    app.run("window.midi_ops", json!({"value": true})).unwrap();
    let before = app.engine.session_arc();
    assert_eq!(render_attacks(&before), [(24_087, 0.5), (48_017, 0.625), (72_123, 0.75)]);
    assert_eq!(before.pool.get(source).unwrap().buffer.channels[0], pcm);
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1600.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(4);
    h.get_by_role_and_label(Role::ComboBox, "Operation").click();
    h.run_steps(3);
    h.get_by_label("groove quantize").click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::CheckBox, "Apply to audio clip attacks").click();
    h.run_steps(2);
    h.get_by_label("Apply Groove").click();
    h.run_steps(4);

    let after = h.state().engine.session();
    let moved = [(24_925, 0.5), (47_425, 0.625), (74_275, 0.75)];
    assert_eq!(render_attacks(after), moved);
    for (mut clip, (attack, _)) in clips.into_iter().zip(moved) {
        clip.start = attack - clip.sync_point;
        assert_eq!(after.find_clip(clip.id).unwrap().1, &clip);
    }
    assert_eq!(after.pool.get(source).unwrap().buffer.channels[0], pcm);
    h.state_mut().run("edit.undo", json!({})).unwrap();
    assert_eq!(*h.state().engine.session(), *before);
}
