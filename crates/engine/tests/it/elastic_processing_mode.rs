use serde_json::json;
use soundcraft_engine::{Engine, edit::place_clip, io};
use soundcraft_model::{ChannelFormat, Clip, FileFormat, Session, TrackKind, elastic_playback};
use soundcraft_time::Range;

#[test]
fn realtime_and_rendered_elastic_keep_pitch_and_duration_and_only_print_when_rendered() {
    let mut s = Session::default();
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Elastic tones"));
    let sr = s.sample_rate.hz();
    let rate = 600.0;
    let samples = (0..24_000).map(|i| (std::f32::consts::TAU * rate * i as f32 / sr as f32).sin() * 0.7).collect();
    let audio = craft_audio::AudioBuffer { sample_rate: sr, channels: vec![samples] };
    let source = io::add_source(&mut s, "Generated tone", audio, None, FileFormat::Wav);
    let clip = Clip::audio(s.new_clip_id(), "Tone", source, 0, 1200, 24_000);
    let id = clip.id;
    place_clip(&mut s, track, clip);
    let mut e = Engine::new(s);
    e.execute("track.elastic", &json!({"track":track,"algorithm":"polyphonic"})).unwrap();
    e.execute("track.elastic_render_mode", &json!({"track":track,"mode":"realtime"})).unwrap();
    let info = e.execute("clip.elastic_properties", &json!({"clip":id,"ratio":1.5})).unwrap();
    assert_eq!(info["rendered"], 0);
    let live = e.session_arc();
    let clip = live.find_clip(id).unwrap().1;
    assert_eq!((clip.source(), clip.length, clip.start), (Some(source), 36_000, 1200));
    assert_eq!(live.sources.len(), 1);
    assert!(elastic_playback::PlaybackPlan::for_clip(&live, clip).is_some());
    let range = Range::new(0, 39_000);
    let render = |s: &Session, block: usize| {
        let mut engine = soundcraft_mix::MixEngine::new(sr as f32, block);
        let mut output = vec![vec![0.0; block]; 2];
        let mut channel = Vec::new();
        for at in (0..range.end).step_by(block) {
            let frames = block.min((range.end - at) as usize);
            engine.render(s, at, frames, &mut output);
            channel.extend_from_slice(&output[0][..frames]);
        }
        channel
    };
    let realtime = render(&live, 256);
    assert_eq!(render(&live, 127), realtime);
    assert!(realtime[..1200].iter().chain(&realtime[37_200..]).all(|sample| *sample == 0.0));
    let tone = &realtime[9000..33_000];
    let crossings = tone.windows(2).filter(|samples| samples[0] <= 0.0 && samples[1] > 0.0).count() as f32;
    let measured = crossings * sr as f32 / tone.len() as f32;
    assert!((rate - measured).abs() < 5.0, "measured {measured} Hz");

    let (bytes, archived) = io::session_bundle(&live).unwrap();
    assert_eq!(archived.sources.len(), 1);
    let mut reopened = Engine::default();
    io::open_session_bytes(&mut reopened, "Reopened real-time Elastic", &bytes).unwrap();
    assert_eq!(render(reopened.session(), 193), realtime);

    e.execute("track.elastic_render_mode", &json!({"track":track,"mode":"rendered"})).unwrap();
    let printed = e.session_arc();
    let edited = printed.find_clip(id).unwrap().1;
    assert_eq!((edited.length, edited.start), (36_000, 1200));
    assert_ne!(edited.source(), Some(source));
    assert_eq!(printed.sources.len(), 2);
    assert!(elastic_playback::PlaybackPlan::for_clip(&printed, edited).is_none());
    assert_eq!(render(&printed, 511), realtime);
    let (bytes, archived) = io::session_bundle(&printed).unwrap();
    assert_eq!(archived.sources.len(), 2);
    io::open_session_bytes(&mut reopened, "Reopened rendered Elastic", &bytes).unwrap();
    assert_eq!(render(reopened.session(), 101), realtime);

    e.execute("track.elastic_render_mode", &json!({"track":track,"mode":"realtime"})).unwrap();
    assert_eq!(e.session().find_clip(id).unwrap().1.source(), Some(source));
    assert_eq!(e.session().sources.len(), 2);
    assert_eq!(render(e.session(), 255), realtime);
    assert!(e.undo());
    assert_eq!(e.session(), printed.as_ref());
}

#[test]
fn a_warped_realtime_clip_materializes_the_same_audio_when_switching_modes() {
    let mut s = Session::default();
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Warped playback"));
    let mut samples = vec![0.0; 16_000];
    samples[2400] = 0.4;
    samples[8100] = 0.8;
    samples[11_500] = 0.3;
    let audio = craft_audio::AudioBuffer { sample_rate: s.sample_rate.hz(), channels: vec![samples] };
    let source = io::add_source(&mut s, "Warp transients", audio, None, FileFormat::Wav);
    let clip = Clip::audio(s.new_clip_id(), "Transient fixture", source, 0, 1500, 14_000);
    let id = clip.id;
    let range = clip.range();
    place_clip(&mut s, track, clip);
    let mut e = Engine::new(s);
    e.execute("track.elastic", &json!({"track":track,"algorithm":"polyphonic"})).unwrap();
    e.execute("track.elastic_render_mode", &json!({"track":track,"mode":"realtime"})).unwrap();
    e.execute("clip.warp_anchors", &json!({"clip":id,"anchors":[2400,8100,11_500]})).unwrap();
    e.execute("clip.warp_interior", &json!({"clip":id,"source":8100,"target":10_800})).unwrap();
    let live = e.session_arc();
    assert_eq!(live.sources.len(), 1);
    let current = live.find_clip(id).unwrap().1;
    assert_eq!(current.source(), Some(source));
    assert_eq!(current.range(), range);
    let realtime = soundcraft_mix::render_clips(&live, track, range);
    assert_eq!(realtime[0][9300], 0.8);
    assert!(e.execute("clip.warp_anchors", &json!({"clip":id,"anchors":[4000,10_500]})).is_err());
    assert_eq!(e.session(), live.as_ref());
    e.execute("track.elastic_render_mode", &json!({"track":track,"mode":"rendered"})).unwrap();
    let printed = e.session();
    assert_eq!(printed.sources.len(), 2);
    assert_eq!(soundcraft_mix::render_clips(printed, track, range), realtime);
    assert_eq!(printed.find_clip(id).unwrap().1.range(), range);
    assert!(e.undo());
    assert_eq!(e.session(), live.as_ref());
}
