use egui::{accesskit::Role, vec2};
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::{Value, json};
use soundcraft_engine::Engine;
use soundcraft_model::{ChannelFormat, Clip, FileFormat, Session, TrackId, TrackKind};
use soundcraft_ui_egui::{Services, SoundApp};

fn add_audio_fixture(session: &mut Session, name: &str, audio: Vec<f32>) -> TrackId {
    let length = audio.len() as i64;
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some(name));
    let source = soundcraft_engine::io::add_source(
        session,
        "Generated hits",
        craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![audio] },
        None,
        FileFormat::Wav,
    );
    let clip = Clip::audio(session.new_clip_id(), "Generated hits", source, 0, 0, length);
    session.track_mut(track).unwrap().playlists[0].clips.push(clip);
    track
}

fn audio_analysis_harness(audio: Vec<f32>) -> Harness<'static, SoundApp> {
    let length = audio.len() as i64;
    let mut app = SoundApp::new(Engine::default(), None, Services::default());
    let track = add_audio_fixture(app.engine.session_mut(), "Analysis fixture", audio);
    app.run("edit.select", json!({"tracks": [track.0], "start": 0, "end": length})).unwrap();
    beat_harness(app)
}

fn beat_harness(mut app: SoundApp) -> Harness<'static, SoundApp> {
    app.run("window.beat_detective", json!({"value": true})).unwrap();
    let mut harness =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1120.0, 840.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    harness.run_steps(4);
    harness
}

fn sine_burst(audio: &mut [f32], at: usize, frequency: f32) {
    for (index, sample) in audio[at..][..4_800].iter_mut().enumerate() {
        let phase = index as f32 * frequency * std::f32::consts::TAU / 48_000.0;
        let ramp = |shape: f32| (1.0 - (shape.clamp(0.0, 1.0) * std::f32::consts::PI).cos()) * 0.5;
        let rise = ramp(index as f32 / 240.0);
        let fall = ramp((4_800 - index) as f32 / 2_400.0);
        *sample = phase.sin() * rise * fall * 0.85;
    }
}

fn analyze(harness: &mut Harness<'_, SoundApp>) -> Value {
    harness.get_by_label("Analyze").click();
    harness.run_steps(2);
    serde_json::from_str(&harness.state().ops.beat_result).unwrap()
}

#[test]
fn beat_analysis_frequency_emphasis_separates_bass_and_treble_attacks() {
    let hits = [(9_600, 130.0), (24_000, 6_000.0), (38_400, 130.0), (52_800, 6_000.0)];
    let mut audio = vec![0.0; 64_000];
    for (at, frequency) in hits {
        sine_burst(&mut audio, at, frequency);
    }
    let mut harness = audio_analysis_harness(audio);
    let project = harness.state().engine.session_arc();
    let assert_hits = |report: Value, expected: &[i64]| {
        let actual = report["beats"].as_array().unwrap();
        assert_eq!(actual.len(), expected.len(), "{report}");
        for (detected, &target) in actual.iter().zip(expected) {
            assert!(detected.as_i64().unwrap().abs_diff(target) <= 480, "{report}, expected {target}");
        }
    };
    assert_hits(analyze(&mut harness), &[9_600, 24_000, 38_400, 52_800]);
    for (selection, expected) in [("Low Frequencies", [9_600, 38_400]), ("High Frequencies", [24_000, 52_800])] {
        harness.get_by_role_and_label(Role::ComboBox, "Frequency Emphasis").click();
        harness.run_steps(2);
        harness.get_by_label(selection).click();
        harness.run_steps(2);
        assert_hits(analyze(&mut harness), &expected);
    }
    assert!(std::sync::Arc::ptr_eq(&harness.state().engine.session_arc(), &project));
}

#[test]
fn beat_analysis_labels_two_bars_of_five_four_without_changing_project_meter() {
    let mut audio = vec![0.0; 240_000];
    for beat in 0..10 {
        sine_burst(&mut audio, 6_000 + beat * 24_000, if beat % 5 == 0 { 180.0 } else { 130.0 });
    }
    let mut harness = audio_analysis_harness(audio);
    let project = harness.state().engine.session_arc();
    let old = project.tempo.meter_at_tick(0);
    assert_eq!((old.numerator, old.denominator), (4, 4));
    assert!(analyze(&mut harness).get("source_meter").is_none());

    harness.get_by_role_and_label(Role::CheckBox, "Describe Selection in Source Bars").click();
    harness.run_steps(2);
    harness.get_by_role_and_label(Role::SpinButton, "Source meter numerator").set_value_accesskit(5.0);
    harness.get_by_role_and_label(Role::SpinButton, "Source Bars").set_value_accesskit(2.0);
    harness.run_steps(2);
    let result = analyze(&mut harness);
    let source = &result["source_meter"];
    assert_eq!(source["bars"], 2);
    assert_eq!(source["numerator"], 5);
    assert_eq!(source["denominator"], 4);
    assert_eq!(source["bpm"], 120.0);
    let labels = source["triggers"].as_array().unwrap();
    assert_eq!(labels.len(), 10, "{result}");
    for (index, trigger) in labels.iter().enumerate() {
        assert_eq!(trigger["bar"], (index / 5 + 1) as u32);
        assert_eq!(trigger["beat"], (index % 5 + 1) as u32);
        assert!(trigger["sample"].as_i64().unwrap().abs_diff(6_000 + index as i64 * 24_000) <= 480);
    }
    harness.get_by_label("2 bars of 5/4 · 120.0 BPM");
    let after = harness.state().engine.session_arc();
    let meter = after.tempo.meter_at_tick(0);
    assert_eq!((meter.numerator, meter.denominator), (4, 4));
    assert!(std::sync::Arc::ptr_eq(&after, &project));
}

#[test]
fn beat_analysis_shows_the_beat_or_subdivision_trigger_set_on_the_timeline_without_creating_markers() {
    let hits = [12_000, 24_000, 36_000, 48_000, 60_000, 72_000];
    let mut audio = vec![0.0; 84_000];
    for at in hits {
        sine_burst(&mut audio, at, 500.0);
    }
    let mut harness = audio_analysis_harness(audio);
    let project = harness.state().engine.session_arc();
    let analyzed = analyze(&mut harness);
    let detected = analyzed["beats"].as_array().unwrap();
    assert_eq!(detected.len(), hits.len(), "{analyzed}");
    for (trigger, source) in detected.iter().zip(hits) {
        assert!(trigger.as_i64().unwrap().abs_diff(source as i64) <= 480);
    }
    harness.get_by_label("Timeline triggers: 6");
    harness.get_by_role_and_label(Role::ComboBox, "Timeline Trigger Detail").click();
    harness.run_steps(2);
    harness.get_by_label("Beats Only").click();
    harness.run_steps(2);
    harness.get_by_label("Timeline triggers: 3");
    assert_eq!(analyzed, serde_json::from_str::<Value>(&harness.state().ops.beat_result).unwrap());
    assert!(std::sync::Arc::ptr_eq(&harness.state().engine.session_arc(), &project));
    assert!(harness.state().engine.session().markers.is_empty());

    harness.get_by_role_and_label(Role::ComboBox, "Timeline Trigger Detail").click();
    harness.run_steps(2);
    harness.get_by_label("Beats and Subdivisions").click();
    harness.run_steps(2);
    harness.get_by_label("Timeline triggers: 6");
}

#[test]
fn corrected_beat_assignment_maps_the_original_hit_without_moving_the_audio_edit() {
    use soundcraft_model::BeatAnchors;
    use soundcraft_time::{BarBeat, TICKS_PER_QUARTER};
    let mut audio = vec![0.0; 120_000];
    for at in [47_000, 71_900, 97_100] {
        sine_burst(&mut audio, at, 440.0);
    }
    let mut harness = audio_analysis_harness(audio);
    let before = harness.state().engine.session_arc();
    let history = harness.state().engine.undo_history();
    let report = analyze(&mut harness);
    let hits: Vec<i64> = report["beats"].as_array().unwrap().iter().map(|value| value.as_i64().unwrap()).collect();
    assert_eq!(hits.len(), 3, "{report}");
    assert!(hits[0].abs_diff(47_000) < 480);

    harness.get_by_role_and_label(Role::CheckBox, "Edit Trigger Assignments").click();
    harness.run_steps(3);
    harness.get_by_role_and_label(Role::SpinButton, "Trigger 1 beat").set_value_accesskit(2.0);
    harness.run_steps(2);
    assert!(std::sync::Arc::ptr_eq(&before, &harness.state().engine.session_arc()));
    assert_eq!(history, harness.state().engine.undo_history());

    harness.get_by_role_and_label(Role::Button, "Generate Tempo Map").click();
    harness.run_steps(3);
    harness.get_by_label("Tempo map generated from 3 triggers");
    let after = harness.state().engine.session_arc();
    let allocated = after.beat_anchors();
    assert_eq!(allocated.iter().map(|anchor| anchor.sample).collect::<Vec<_>>(), hits);
    assert_eq!(after.tempo.bar_beat_at_tick(allocated[0].tick), BarBeat { bar: 1, beat: 2, tick: 0 });
    assert_eq!(allocated[0].tick, TICKS_PER_QUARTER);
    for anchor in allocated {
        assert_eq!(after.tempo.tick_to_samples(anchor.tick, after.sample_rate), anchor.sample);
    }
    let (a, b) = (&before.tracks[0].playlists[0].clips[0], &after.tracks[0].playlists[0].clips[0]);
    assert_eq!((a.id, a.start, a.length), (b.id, b.start, b.length));
    let source = before.sources[0].id;
    assert!(std::sync::Arc::ptr_eq(before.pool.get(source).unwrap(), after.pool.get(source).unwrap()));
    assert!(after.markers.is_empty());
    harness.state_mut().run("edit.undo", json!({})).unwrap();
    assert_eq!(harness.state().engine.session().tempo, before.tempo);
}

#[test]
fn beat_separation_places_a_twenty_millisecond_lead_in_and_keeps_the_attack_as_a_sync_point() {
    let mut audio = vec![0.0; 64_000];
    for at in [10_000, 32_000, 52_000] {
        sine_burst(&mut audio, at, 420.0);
    }
    let mut harness = audio_analysis_harness(audio);
    let original = harness.state().engine.session_arc();
    let result = analyze(&mut harness);
    let hits: Vec<_> = result["beats"].as_array().unwrap().iter().map(|sample| sample.as_i64().unwrap()).collect();
    assert_eq!(hits.len(), 3, "{result}");

    harness.get_by_role_and_label(Role::CheckBox, "Separate clips at detected beats").click();
    harness.run_steps(2);
    harness.get_by_role_and_label(Role::SpinButton, "Pre-hit Padding (ms)").set_value_accesskit(20.0);
    harness.run_steps(2);
    harness.get_by_role_and_label(Role::Button, "Apply").click();
    harness.run_steps(2);
    let session = harness.state().engine.session();
    let clips = session.tracks[0].clips();
    assert_eq!(clips.len(), 4);
    assert_eq!(clips.last().unwrap().end(), 64_000);
    for (clip, hit) in clips.iter().skip(1).zip(hits) {
        assert_eq!(clip.start, hit - 960);
        assert_eq!(clip.start + clip.sync_point, hit);
    }
    let source = original.sources[0].id;
    assert!(std::sync::Arc::ptr_eq(original.pool.get(source).unwrap(), session.pool.get(source).unwrap()));
    harness.state_mut().run("edit.undo", json!({})).unwrap();
    assert_eq!(harness.state().engine.session().tracks[0].clips().len(), 1);
}

#[test]
fn approved_kick_and_snare_triggers_merge_an_overhead_duplicate_and_reopen_without_analysis() {
    use soundcraft_model::BeatAnchors;
    let mut app = SoundApp::new(Engine::default(), None, Services::default());
    let session = app.engine.session_mut();
    let fixture = |sample, pitch| {
        let mut audio = vec![0.0; 72_000];
        sine_burst(&mut audio, sample, pitch);
        audio
    };
    let kick = add_audio_fixture(session, "Kick", fixture(24_000, 140.0));
    let snare = add_audio_fixture(session, "Snare", fixture(48_000, 740.0));
    let overhead = add_audio_fixture(session, "Overhead", fixture(24_120, 850.0));
    let mut harness = beat_harness(app);
    harness.get_by_role_and_label(Role::CheckBox, "Trigger Collections").click();
    harness.run_steps(2);
    harness.get_by_role_and_label(Role::TextInput, "Trigger collection name").focus();
    harness.run_steps(2);
    harness.event(egui::Event::Text("Drum Session".into()));
    harness.run_steps(2);

    let mut original_hits = Vec::new();
    for (track, expected, duplicate) in [(kick, 1, 0), (snare, 2, 0), (overhead, 2, 1)] {
        harness.state_mut().run("edit.select", json!({"tracks":[track.0], "start":0, "end":72_000})).unwrap();
        harness.run_steps(2);
        let result = analyze(&mut harness);
        assert_eq!(result["count"], 1);
        original_hits.push(result["beats"][0].as_i64().unwrap());
        harness.get_by_role_and_label(Role::Button, "Collect Approved Triggers").click();
        harness.run_steps(2);
        harness.get_by_label(format!("Saved {expected} triggers · {duplicate} duplicates combined"));
    }
    let (bundle, _) = soundcraft_engine::io::session_bundle(harness.state().engine.session()).unwrap();
    let mut reopened = Engine::default();
    soundcraft_engine::io::open_session_bytes(&mut reopened, "Collected.scraftz", &bundle).unwrap();
    let stored = reopened.execute("event.trigger_collection", &json!({"action":"load", "name":"Drum Session"})).unwrap();
    assert_eq!(stored["triggers"].as_array().unwrap().len(), 2);
    assert_eq!(stored["triggers"][0]["tracks"], json!([kick.0, overhead.0]));
    assert_eq!(stored["triggers"][1]["tracks"], json!([snare.0]));
    assert_eq!(stored["triggers"][0]["sample"], original_hits[0]);
    assert_eq!(stored["triggers"][1]["sample"], original_hits[1]);
    let mut reopened = beat_harness(SoundApp::new(reopened, None, Services::default()));
    reopened.get_by_role_and_label(Role::CheckBox, "Trigger Collections").click();
    reopened.run_steps(2);
    reopened.get_by_role_and_label(Role::ComboBox, "Saved Trigger Collections").click();
    reopened.run_steps(2);
    reopened.get_by_label("Drum Session").click();
    reopened.run_steps(2);
    reopened.get_by_role_and_label(Role::Button, "Load Trigger Collection").click();
    reopened.run_steps(2);
    reopened.get_by_label("Loaded 2 saved triggers");
    reopened.get_by_label("Timeline triggers: 2");
    assert!(reopened.state().ops.beat_result.is_empty());
    reopened.get_by_role_and_label(Role::CheckBox, "Edit Trigger Assignments").click();
    reopened.run_steps(2);
    reopened.get_by_role_and_label(Role::Button, "Generate Tempo Map").click();
    reopened.run_steps(2);
    let recovered = reopened.state().engine.session().beat_anchors();
    assert_eq!(recovered.iter().map(|anchor| anchor.sample).collect::<Vec<_>>(), original_hits[..2]);
    assert!(reopened.state().engine.session().markers.is_empty());
}
