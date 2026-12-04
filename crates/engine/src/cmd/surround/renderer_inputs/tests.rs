use super::*;
use soundcraft_model::ChannelFormat;

#[test]
fn renderer_defaults_keep_their_addresses_and_do_not_repurpose_existing_bus_names() {
    let mut engine = Engine::default();
    let existing = engine.session_mut().add_bus("Renderer Bed", ChannelFormat::Stereo);
    let create = engine.execute("setup.create_renderer_inputs", &json!({})).unwrap();
    let inputs = create["inputs"].as_array().unwrap();
    let expected = [(0, 10), (1, 1), (2, 1), (3, 2), (4, 2)];
    let actual: Vec<_> = inputs.iter().map(|input| (input["address"].as_u64().unwrap(), input["channels"].as_u64().unwrap())).collect();
    assert_eq!(actual, expected);
    assert_ne!(inputs[0]["bus"], json!(existing));
    assert_eq!(engine.session().bus(existing).unwrap().format, ChannelFormat::Stereo);
    let count = engine.session().busses.len();
    assert_eq!(engine.execute("setup.create_renderer_inputs", &json!({})).unwrap(), create);
    assert_eq!(engine.session().busses.len(), count);

    let (bundle, _) = crate::io::session_bundle(engine.session()).unwrap();
    let mut reopened = Engine::default();
    crate::io::open_session_bytes(&mut reopened, "Renderer routing", &bundle).unwrap();
    assert_eq!(reopened.execute("setup.renderer_inputs", &json!({})).unwrap(), create);
}

#[test]
fn two_addressed_objects_render_separate_dry_pcm_and_reopen_on_the_same_inputs() {
    use soundcraft_model::{Clip, FileFormat};
    use soundcraft_time::Range;

    let mut engine = Engine::default();
    engine.execute("setup.create_renderer_inputs", &json!({})).unwrap();
    let mut routed = Vec::new();
    for (address, level) in [(1, 0.125), (2, -0.25)] {
        let name = format!("Dry object {address}");
        engine.execute("track.new", &json!({"name":name,"format":"mono"})).unwrap();
        let id = engine.session().track_by_name(&name).unwrap().id;
        engine.execute("mix.surround_pan", &json!({"track":id,"x":0.4,"y":0.0,"divergence":1.0})).unwrap();
        let session = engine.session_mut();
        let data = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![level; 1024]] };
        let source = crate::io::add_source(session, &name, data, None, FileFormat::Wav);
        let clip = Clip::audio(session.new_clip_id(), &name, source, 0, 0, 1024);
        session.track_mut(id).unwrap().playlist_mut().unwrap().clips.push(clip);
        engine.execute("mix.assign_renderer_object", &json!({"track":id,"address":address})).unwrap();
        routed.push((id, address, level));
    }
    assert!(engine.execute("mix.assign_renderer_object", &json!({"track":routed[0].0,"address":2})).is_err());
    let (bundle, _) = crate::io::session_bundle(engine.session()).unwrap();
    let mut reopened = Engine::default();
    crate::io::open_session_bytes(&mut reopened, "Dry objects", &bundle).unwrap();

    for (track, address, level) in routed {
        let session = reopened.session();
        let (_, bus) = renderer_inputs::inputs(session).find(|(number, _)| *number == address).unwrap();
        assert_eq!(session.track(track).unwrap().mixer.output, Route::Bus(bus.id));
        assert!(soundcraft_model::object_presentation::is_object(&session.edit, track));
        let audio = soundcraft_mix::render_bus(session, bus.id, Range::new(0, 1024), 128);
        assert_eq!(audio.len(), 1);
        assert!(audio[0][128..896].iter().all(|value| *value == level));
    }
}

#[test]
fn renderer_import_keeps_named_formats_and_reports_conflicts_without_reassigning_a_bus() {
    let mut engine = Engine::default();
    let local = engine.session_mut().add_bus("Local Dialogue", ChannelFormat::Stereo);
    let packet = json!({"inputs":[
        {"address":0,"name":"Main Bed","format":"7.1.2"},
        {"address":17,"name":"Mono Item","format":"Mono"},
        {"address":18,"name":"Stereo Item","format":"Stereo"},
        {"address":19,"name":"Local Dialogue","format":"Mono"},
    ]});
    let first = engine.execute("setup.import_renderer_inputs", &packet).unwrap();
    assert_eq!(first, json!({"imported":3,"reused":0,"conflicts":["Local Dialogue"]}));
    let inputs = engine.execute("setup.renderer_inputs", &json!({})).unwrap();
    assert_eq!(inputs["inputs"][1]["address"], 17);
    assert_eq!(inputs["inputs"][1]["channels"], 1);
    assert_eq!(inputs["inputs"][2]["channels"], 2);
    assert_eq!(engine.session().bus(local).unwrap().format, ChannelFormat::Stereo);
    assert_eq!(engine.execute("setup.import_renderer_inputs", &packet).unwrap(), json!({"imported":0,"reused":3,"conflicts":["Local Dialogue"]}));
    let duplicate = json!({"inputs":[{"address":20,"name":"Other","format":"Mono"},{"address":20,"name":"Collision","format":"Mono"}]});
    assert!(engine.execute("setup.import_renderer_inputs", &duplicate).is_err());
    assert_eq!(engine.execute("setup.renderer_inputs", &json!({})).unwrap(), inputs);
}

#[test]
fn shared_object_audio_sums_while_metadata_follows_exactly_one_controller() {
    use soundcraft_model::{AutoParam, Clip, FileFormat, surround_automation::SurroundLane};
    use soundcraft_time::Range;
    let mut engine = Engine::default();
    engine.execute("setup.create_renderer_inputs", &json!({})).unwrap();
    let mut ids = Vec::new();
    for (name, level) in [("First feeder", 0.125), ("Second feeder", 0.25)] {
        engine.execute("track.new", &json!({"name":name,"format":"mono"})).unwrap();
        let track = engine.session().track_by_name(name).unwrap().id;
        let session = engine.session_mut();
        let audio = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![level; 1024]] };
        let source = crate::io::add_source(session, name, audio, None, FileFormat::Wav);
        let clip = Clip::audio(session.new_clip_id(), name, source, 0, 0, 1024);
        session.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(clip);
        engine.execute("mix.assign_renderer_object", &json!({"track":track,"address":1,"shared":true})).unwrap();
        ids.push(track);
    }
    let [first, second] = ids.as_slice() else { panic!("two source tracks expected") };
    assert_eq!(renderer_inputs::object_controller(engine.session(), 1), Some(*first));
    let monitor = |engine: &Engine| {
        let session = engine.session();
        let bus = renderer_inputs::inputs(session).find_map(|(address, bus)| (address == 1).then_some(bus.id)).unwrap();
        soundcraft_mix::render_bus(session, bus, Range::new(0, 1024), 128)
    };
    let initial = monitor(&engine);
    assert_eq!(initial[0][200], 0.375);
    engine.transport.playing = true;
    engine.execute("automation.record_renderer_motion", &json!({"positions":[{"address":1,"sample":128,"position":[-1.0,1.0,0.5]}]})).unwrap();
    engine.execute("mix.renderer_object_controller", &json!({"track":second})).unwrap();
    engine.execute("automation.record_renderer_motion", &json!({"positions":[{"address":1,"sample":256,"position":[1.0,-1.0,0.75]}]})).unwrap();
    let param = AutoParam::parse(SurroundLane::LeftRight.id()).unwrap();
    let session = engine.session();
    let first_lane = session.track(*first).unwrap().lane(&param).unwrap();
    let second_lane = session.track(*second).unwrap().lane(&param).unwrap();
    assert_eq!(first_lane.points.iter().map(|p| (p.at, p.value)).collect::<Vec<_>>(), [(128, -1.0)]);
    assert_eq!(second_lane.points.iter().map(|p| (p.at, p.value)).collect::<Vec<_>>(), [(256, 1.0)]);
    assert_eq!(monitor(&engine), initial);
    let (bundle, _) = crate::io::session_bundle(session).unwrap();
    let mut reopened = Engine::default();
    crate::io::open_session_bytes(&mut reopened, "Shared object", &bundle).unwrap();
    assert_eq!(renderer_inputs::object_controller(reopened.session(), 1), Some(*second));
    assert_eq!(monitor(&reopened), initial);
}
