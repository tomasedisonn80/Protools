use super::*;
use serde_json::json;
use soundcraft_dsp::PluginInfo;
use soundcraft_engine::Engine;
use soundcraft_mix::{
    InstanceSpec,
    tracking_dsp::{Backend, RouteCapacity, Status},
};
use soundcraft_model::{ChannelFormat, Clip, FileFormat, Insert, Route, SendSlot, TrackKind};
use std::sync::atomic::AtomicUsize;

struct FixtureAdapter {
    processed: Arc<AtomicUsize>,
    connected: bool,
    capacity: Option<Arc<AtomicUsize>>,
    route_slots: Option<Arc<[AtomicUsize; 2]>>,
}

impl Backend for FixtureAdapter {
    fn available(&self) -> bool {
        self.connected
    }

    fn insert_capacity(&self) -> Option<usize> {
        self.capacity.as_ref().map(|slots| slots.load(Ordering::Relaxed))
    }

    fn route_capacity(&self) -> RouteCapacity {
        self.route_slots.as_ref().map_or_else(RouteCapacity::default, |slots| RouteCapacity {
            sends: Some(slots[0].load(Ordering::Relaxed)),
            outputs: Some(slots[1].load(Ordering::Relaxed)),
        })
    }

    fn supports(&self, spec: &InstanceSpec) -> bool {
        spec.id == "gain"
    }

    fn prepare(&mut self, spec: &InstanceSpec, rate: f32, frames: usize) -> Option<Box<dyn Plugin>> {
        let mut inner = soundcraft_dsp::create(&spec.id)?;
        inner.prepare(rate, frames, spec.ch);
        Some(Box::new(FixtureGain { inner, processed: Arc::clone(&self.processed) }))
    }
}

struct FixtureGain {
    inner: Box<dyn Plugin>,
    processed: Arc<AtomicUsize>,
}

impl Plugin for FixtureGain {
    fn info(&self) -> &'static PluginInfo {
        self.inner.info()
    }
    fn prepare(&mut self, rate: f32, frames: usize, channels: usize) {
        self.inner.prepare(rate, frames, channels);
    }
    fn reset(&mut self) {
        self.inner.reset();
    }
    fn param(&self, id: &str) -> Option<f32> {
        self.inner.param(id)
    }
    fn set_param(&mut self, id: &str, value: f32) -> bool {
        self.inner.set_param(id, value)
    }
    fn process(&mut self, buffers: &mut [Vec<f32>], frames: usize) {
        self.processed.fetch_add(frames, Ordering::Relaxed);
        self.inner.process(buffers, frames);
        for channel in buffers {
            for sample in channel.iter_mut().take(frames) {
                *sample *= 2.0;
            }
        }
    }
}

#[test]
fn tracking_dsp_switches_armed_inserts_restores_host_state_and_keeps_the_wet_return() {
    let mut engine = Engine::default();
    let track = engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Tracking"));
    let aux = engine.session_mut().add_track(TrackKind::Aux, ChannelFormat::Stereo, Some("Host Room"));
    let bus = engine.session_mut().add_bus("Room Input", ChannelFormat::Stereo);
    let wet_bus = engine.session_mut().add_bus("Room Return", ChannelFormat::Stereo);
    let session = engine.session_mut();
    session.edit.click = false;
    let mut pulse = vec![0.0; 8192];
    // Let the reverb reach its authored fully-wet setting before the impulse.
    const PULSE: usize = 3072;
    pulse[PULSE] = 0.125;
    let source = soundcraft_engine::io::add_source(
        session,
        "Original pulse",
        craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![pulse.clone(), pulse] },
        None,
        FileFormat::Wav,
    );
    let clip = Clip::audio(session.new_clip_id(), "Original pulse", source, 0, 0, 8192);
    let strip = session.track_mut(track).unwrap();
    strip.playlist_mut().unwrap().clips.push(clip);
    strip.mixer.inserts[0] = Some(Insert::new("gain"));
    strip.mixer.inserts[1] = Some(Insert::new("invert"));
    let mut already_bypassed = Insert::new("invert");
    already_bypassed.bypass = true;
    strip.mixer.inserts[2] = Some(already_bypassed);
    let mut send = SendSlot::new(Route::Bus(bus));
    send.level_db = 0.0;
    strip.mixer.sends[0] = Some(send);
    let room = session.track_mut(aux).unwrap();
    room.mixer.input = Route::Bus(bus);
    room.mixer.output = Route::Bus(wet_bus);
    let mut reverb = Insert::new("room_reverb");
    reverb.params.insert("mix".into(), 100.0);
    reverb.params.insert("pre_delay".into(), 10.0);
    room.mixer.inserts[0] = Some(reverb);
    engine.execute("mix.tracking_dsp_host", &json!({"track":aux,"host":true})).unwrap();
    engine.execute("setup.tracking_dsp", &json!({"enabled":true})).unwrap();

    let (player, mut callback) = Player::callback_fixture(engine.session_arc());
    let processed = Arc::new(AtomicUsize::new(0));
    let mut run = |player: &Player| {
        player.play(0, None, None);
        let mut samples = vec![0.0f32; 8192 * 2];
        callback(&mut samples);
        samples
    };
    player.set_tracking_dsp_backend(
        Some(Box::new(FixtureAdapter { processed: Arc::clone(&processed), connected: true, capacity: None, route_slots: None })),
        engine.session_arc(),
    );
    let host = run(&player);
    assert!(host[PULSE * 2] < -0.01, "the host-only phase inverter processes the original audio");
    assert_eq!(processed.load(Ordering::Relaxed), 0);
    assert_eq!(player.meters().tracks[&track].tracking_dsp, Status::Host);

    engine.execute("mix.record_arm", &json!({"track":track,"value":true})).unwrap();
    player.update_session(engine.session_arc());
    let active = run(&player);
    assert!(
        (active[PULSE * 2] - 0.25).abs() < 0.008,
        "the selected adapter processes the impulse without the host-only inverter: {}",
        active[PULSE * 2]
    );
    assert!(processed.load(Ordering::Relaxed) > 0, "the backend must actually process blocks");
    let meters = player.meters();
    assert_eq!(meters.tracks[&track].tracking_dsp, Status::Active);
    assert_eq!(meters.tracks[&aux].tracking_dsp, Status::HostPinned);
    // Listen to just the auxiliary output while both paths run. Do not compare the dry
    // impulse through the sum of a newly initialized reverb and its existing tail.
    let mut monitoring = engine.session().clone();
    soundcraft_model::renderer_monitor::set_bus(&mut monitoring.edit, Some(wet_bus));
    player.update_session(Arc::new(monitoring));
    let wet = run(&player);
    assert!(wet[(PULSE + 1000) * 2..].iter().any(|&sample| sample.abs() > 1.0e-5), "host reverb remains audible after the impulse");
    assert_eq!(player.meters().tracks[&track].tracking_dsp, Status::Active);
    let used = processed.load(Ordering::Relaxed);

    engine.execute("mix.record_arm", &json!({"track":track,"value":false})).unwrap();
    player.update_session(engine.session_arc());
    let restored = run(&player);
    assert_eq!(player.meters().tracks[&track].tracking_dsp, Status::Host);
    assert_eq!(restored[PULSE * 2], host[PULSE * 2]);
    assert_eq!(processed.load(Ordering::Relaxed), used);
    let saved = &engine.session().track(track).unwrap().mixer.inserts;
    assert!(!saved[0].as_ref().unwrap().bypass && !saved[1].as_ref().unwrap().bypass && saved[2].as_ref().unwrap().bypass);

    engine.execute("mix.record_arm", &json!({"track":track,"value":true})).unwrap();
    player.set_tracking_dsp_backend(
        Some(Box::new(FixtureAdapter { processed: Arc::clone(&processed), connected: false, capacity: None, route_slots: None })),
        engine.session_arc(),
    );
    let offline = run(&player);
    assert!(!player.tracking_dsp_available());
    assert_eq!(player.meters().tracks[&track].tracking_dsp, Status::Unavailable);
    assert_eq!(offline[PULSE * 2], restored[PULSE * 2]);
    assert_eq!(processed.load(Ordering::Relaxed), used);
}

#[test]
fn tracking_dsp_propagates_to_related_returns_and_recovers_from_insert_capacity() {
    use soundcraft_mix::tracking_dsp::InsertStatus;
    let mut engine = Engine::default();
    let root = engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Armed"));
    let dependent = engine.session_mut().add_track(TrackKind::Aux, ChannelFormat::Stereo, Some("Routed Return"));
    let unrelated = engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Unrelated"));
    let bus = engine.session_mut().add_bus("Tracking Return Input", ChannelFormat::Stereo);
    let session = engine.session_mut();
    session.edit.click = false;
    // Leave several time constants for the real gain insert to settle before the pulse.
    const PULSE: usize = 6144;
    for (track, pulse_index) in [(root, PULSE), (unrelated, PULSE + 16)] {
        let mut pcm = vec![0.0; 8192];
        pcm[pulse_index] = 0.125;
        let source = soundcraft_engine::io::add_source(
            session,
            "Original pulse",
            craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![pcm.clone(), pcm] },
            None,
            FileFormat::Wav,
        );
        let clip = Clip::audio(session.new_clip_id(), "Original pulse", source, 0, 0, 8192);
        let track = session.track_mut(track).unwrap();
        track.playlist_mut().unwrap().clips.push(clip);
        track.mixer.inserts[0] = Some(Insert::new("gain"));
    }
    session.track_mut(root).unwrap().mixer.output = Route::Bus(bus);
    let aux = session.track_mut(dependent).unwrap();
    aux.mixer.input = Route::Bus(bus);
    let mut trim = Insert::new("gain");
    trim.params.insert("gain".into(), -12.0412);
    aux.mixer.inserts[0] = Some(trim);
    engine.execute("setup.tracking_dsp", &json!({"enabled":true})).unwrap();
    engine.execute("mix.record_arm", &json!({"track":root,"value":true})).unwrap();
    let (player, mut callback) = Player::callback_fixture(engine.session_arc());
    let capacity = Arc::new(AtomicUsize::new(2));
    let processed = Arc::new(AtomicUsize::new(0));
    player.set_tracking_dsp_backend(
        Some(Box::new(FixtureAdapter {
            processed: Arc::clone(&processed),
            connected: true,
            capacity: Some(Arc::clone(&capacity)),
            route_slots: None,
        })),
        engine.session_arc(),
    );
    let mut run = |player: &Player| {
        player.play(0, None, None);
        let mut samples = vec![0.0f32; 8192 * 2];
        callback(&mut samples);
        samples
    };
    let initial = run(&player);
    let meters = player.meters();
    assert_eq!(meters.tracks[&root].tracking_dsp_inserts[0], InsertStatus::Direct);
    assert_eq!(meters.tracks[&dependent].tracking_dsp_inserts[0], InsertStatus::Inherited);
    assert_eq!(meters.tracks[&dependent].tracking_dsp, Status::Inherited);
    assert_eq!(meters.tracks[&unrelated].tracking_dsp_inserts[0], InsertStatus::Host);
    assert!((initial[PULSE * 2] - 0.125).abs() < 0.004, "inherited DSP pulse: {}", initial[PULSE * 2]);
    assert_eq!(initial[(PULSE + 16) * 2], 0.125);

    capacity.store(1, Ordering::Relaxed);
    player.update_session(engine.session_arc());
    let limited = run(&player);
    let meters = player.meters();
    assert_eq!(meters.tracks[&root].tracking_dsp_inserts[0], InsertStatus::Direct);
    assert_eq!(meters.tracks[&dependent].tracking_dsp_inserts[0], InsertStatus::Capacity);
    assert_eq!(meters.tracks[&dependent].tracking_dsp, Status::CapacityUnavailable);
    assert_eq!(limited[PULSE * 2], 0.25, "the unavailable insert is bypassed, not substituted with host gain");
    assert_eq!(limited[(PULSE + 16) * 2], initial[(PULSE + 16) * 2]);

    capacity.store(2, Ordering::Relaxed);
    player.update_session(engine.session_arc());
    let recovered = run(&player);
    assert!((recovered[PULSE * 2] - initial[PULSE * 2]).abs() < 0.004, "recovered DSP pulse: {}", recovered[PULSE * 2]);
    assert_eq!(player.meters().tracks[&dependent].tracking_dsp_inserts[0], InsertStatus::Inherited);
    let used = processed.load(Ordering::Relaxed);

    engine.execute("mix.record_arm", &json!({"track":root,"value":false})).unwrap();
    player.update_session(engine.session_arc());
    let host = run(&player);
    assert!((host[PULSE * 2] - 0.03125).abs() < 0.004, "restored host pulse: {}", host[PULSE * 2]);
    assert_eq!(player.meters().tracks[&dependent].tracking_dsp_inserts[0], InsertStatus::Host);
    assert_eq!(processed.load(Ordering::Relaxed), used);
    let aux = engine.session().track(dependent).unwrap();
    assert_eq!(aux.mixer.input, Route::Bus(bus));
    assert!(!aux.mixer.inserts[0].as_ref().unwrap().bypass);
}

#[test]
fn tracking_dsp_routes_lose_and_recover_independent_send_and_output_allocations() {
    let mut engine = Engine::default();
    let dry = engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Dry with fanout"));
    let first_send = engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("First send"));
    let next_send = engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Next send"));
    let aux = engine.session_mut().add_track(TrackKind::Aux, ChannelFormat::Stereo, Some("Fanout return"));
    let session = engine.session_mut();
    session.edit.click = false;
    let main_bus = session.add_bus("Primary path", ChannelFormat::Stereo);
    let fanout_bus = session.add_bus("Extra output path", ChannelFormat::Stereo);
    let first_bus = session.add_bus("First send path", ChannelFormat::Stereo);
    let next_bus = session.add_bus("Next send path", ChannelFormat::Stereo);
    soundcraft_model::output_fanout::set(session, dry, &[Route::Bus(main_bus), Route::Bus(fanout_bus)]);
    let return_strip = session.track_mut(aux).unwrap();
    return_strip.mixer.input = Route::Bus(fanout_bus);
    return_strip.mixer.output = Route::None;
    return_strip.mixer.inserts[0] = Some(Insert::new("gain"));
    const PULSE: usize = 1024;
    for (offset, track, send) in [(0, dry, None), (16, first_send, Some(first_bus)), (32, next_send, Some(next_bus))] {
        let mut pcm = vec![0.0; 4096];
        pcm[PULSE + offset] = 0.125;
        let source = soundcraft_engine::io::add_source(
            session,
            "Route impulse",
            craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![pcm.clone(), pcm] },
            None,
            FileFormat::Wav,
        );
        let clip = Clip::audio(session.new_clip_id(), "Route impulse", source, 0, 0, 4096);
        let strip = session.track_mut(track).unwrap();
        strip.playlist_mut().unwrap().clips.push(clip);
        strip.mixer.inserts[0] = Some(Insert::new("gain"));
        if let Some(bus) = send {
            strip.mixer.output = Route::None;
            let mut assignment = SendSlot::new(Route::Bus(bus));
            assignment.level_db = 0.0;
            strip.mixer.sends[0] = Some(assignment);
        }
    }
    engine.execute("setup.tracking_dsp", &json!({"enabled":true})).unwrap();
    for track in [dry, first_send, next_send] {
        engine.execute("mix.record_arm", &json!({"track":track,"value":true})).unwrap();
    }
    let (player, mut callback) = Player::callback_fixture(engine.session_arc());
    let route_slots = Arc::new([AtomicUsize::new(1), AtomicUsize::new(1)]);
    player.set_tracking_dsp_backend(
        Some(Box::new(FixtureAdapter {
            processed: Arc::new(AtomicUsize::new(0)),
            connected: true,
            capacity: None,
            route_slots: Some(Arc::clone(&route_slots)),
        })),
        engine.session_arc(),
    );
    let mut run = |bus, offset, expected| {
        let mut monitoring = engine.session().clone();
        soundcraft_model::renderer_monitor::set_bus(&mut monitoring.edit, Some(bus));
        player.update_session(Arc::new(monitoring));
        player.play(0, None, None);
        let mut samples = vec![0.0f32; 4096 * 2];
        callback(&mut samples);
        assert_eq!(samples[(PULSE + offset) * 2], expected);
        assert_eq!(samples[(PULSE + offset) * 2 + 1], expected);
        if expected == 0.0 {
            assert!(samples.iter().all(|&sample| sample == 0.0), "unallocated route must carry no audio");
        }
        player.meters()
    };
    run(main_bus, 0, 0.25);
    run(first_bus, 16, 0.25);
    run(fanout_bus, 0, 0.0);
    let limited = run(next_bus, 32, 0.0);
    assert_eq!(limited.tracks[&dry].tracking_dsp, Status::Active);
    assert_eq!(limited.tracks[&dry].tracking_dsp_routes.outputs.as_deref(), Some([Route::Bus(fanout_bus)].as_slice()));
    assert!(!limited.tracks[&dry].tracking_dsp_routes.sends.contains(&true));
    assert!(limited.tracks[&next_send].tracking_dsp_routes.sends[0]);
    assert_eq!(limited.tracks[&next_send].tracking_dsp_routes.outputs, None);
    assert_eq!(limited.tracks[&next_send].send_peaks[0], 0.0);
    assert_eq!(limited.tracks[&aux].tracking_dsp, Status::Host);

    route_slots[1].store(2, Ordering::Relaxed);
    let output_restored = run(fanout_bus, 0, 0.25);
    assert_eq!(output_restored.tracks[&dry].tracking_dsp_routes.outputs, None);
    assert!(output_restored.tracks[&next_send].tracking_dsp_routes.sends[0]);
    assert_eq!(output_restored.tracks[&aux].tracking_dsp, Status::Inherited);
    run(next_bus, 32, 0.0);

    route_slots[0].store(2, Ordering::Relaxed);
    let all_restored = run(next_bus, 32, 0.25);
    assert_eq!(all_restored.tracks[&next_send].tracking_dsp_routes, Default::default());
    assert_eq!(all_restored.tracks[&next_send].send_peaks[0], 0.25);
    let session = engine.session();
    assert_eq!(
        soundcraft_model::output_fanout::routes(session, session.track(dry).unwrap()).collect::<Vec<_>>(),
        [Route::Bus(main_bus), Route::Bus(fanout_bus)]
    );
    assert_eq!(session.track(next_send).unwrap().mixer.sends[0].as_ref().unwrap().target, Route::Bus(next_bus));
    assert!(!session.edit.flag(&soundcraft_model::inactive_send_flag(next_send, 0)));
    assert!(!session.edit.flag(&soundcraft_model::inactive_output_flag(dry)));
}
