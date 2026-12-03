use serde_json::json;
use soundcraft_engine::{Engine, edit, io};
use soundcraft_mix::{MixEngine, render_range};
use soundcraft_model::{ChannelFormat, Clip, FileFormat, Session, TrackKind};
use soundcraft_time::Range;

#[test]
fn time_shift_uses_the_configured_sample_delay_from_the_first_stereo_block() {
    const FRAMES: usize = 512;
    const DELAY: usize = 123;
    let mut session = Session::default();
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Precise delay"));
    let rate = session.sample_rate.hz();
    let mut pcm = vec![vec![0.0; FRAMES]; 2];
    pcm[0][5] = 0.5;
    pcm[0][100] = -0.3;
    pcm[1][61] = -0.25;
    pcm[1][130] = 0.125;
    let input = craft_audio::AudioBuffer { sample_rate: rate, channels: pcm };
    let source = io::add_source(&mut session, "Distinct stereo impulses", input, None, FileFormat::Wav);
    let clip = Clip::audio(session.new_clip_id(), "Stereo impulses", source, 0, 0, FRAMES as i64);
    edit::place_clip(&mut session, track, clip);
    let mut engine = Engine::new(session);
    let range = Range::new(0, FRAMES as i64);
    let dry = render_range(engine.session(), range, 64);
    let expected: Vec<_> = dry.iter().map(|c| (0..FRAMES).map(|i| i.checked_sub(DELAY).map_or(0.0, |j| c[j])).collect::<Vec<_>>()).collect();
    engine.execute("mix.insert", &json!({"track": track.0, "plugin": "time_shift", "params": {"delay_samples": DELAY}})).unwrap();
    let s = engine.session();
    for block in [32, 64, 128] {
        let mut mixer = MixEngine::new(rate as f32, block);
        let mut chunk = vec![vec![0.0; block]; 2];
        let mut streamed = vec![Vec::new(); 2];
        for start in (0..FRAMES).step_by(block) {
            mixer.render(s, start as i64, block, &mut chunk);
            for (out, channel) in streamed.iter_mut().zip(&chunk) {
                out.extend_from_slice(channel);
            }
        }
        assert_eq!(mixer.reported_path_latency(s, 0), 0, "the intentional delay is not compensation latency");
        assert_eq!(streamed, expected, "realtime block size {block}");
        assert_eq!(render_range(s, range, block), expected, "offline block size {block}");
    }
}
