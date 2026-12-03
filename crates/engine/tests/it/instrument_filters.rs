use serde_json::json;
use soundcraft_dsp::spectrum::magnitude_db;
use soundcraft_engine::{Engine, io};
use soundcraft_time::Range;

#[test]
fn synth_filter_types_keep_their_passbands_after_reopening() {
    let mut e = Engine::default();
    let result = e.execute("track.new", &json!({"kind": "instrument", "instrument": "subtractive_synth"})).unwrap();
    let track = result["tracks"][0].as_u64().unwrap();
    for (param, value) in [("osc1_wave", 2), ("osc_mix", 0), ("cutoff", 440), ("resonance", 70), ("filter_env_amount", 0), ("amp_sustain", 100)] {
        e.execute("mix.instrument_param", &json!({"track": track, "param": param, "value": value})).unwrap();
    }

    let result = e.execute("midi.new_clip", &json!({"track": track, "start": 0, "length": 48_000})).unwrap();
    let clip = result["clip"].as_u64().unwrap();
    // Three simultaneous sine tones well below, at, and well above the 440 Hz cutoff.
    let notes = [(33, 55.0), (69, 440.0), (105, 3520.0)];
    for (pitch, _) in notes {
        e.execute("midi.note_add", &json!({"clip": clip, "pitch": pitch, "start_ticks": 0, "length_ticks": 960, "velocity": 100})).unwrap();
    }

    // Leave the mode absent in the first session to exercise the legacy Low Pass default.
    let [legacy, high, band, low] = [None, Some(1), Some(2), Some(0)].map(|mode| {
        if let Some(value) = mode {
            e.execute("mix.instrument_param", &json!({"track": track, "param": "filter_type", "value": value})).unwrap();
        }
        let (bytes, _) = io::session_bundle(e.session()).unwrap();
        let mut opened = Engine::default();
        io::open_session_bytes(&mut opened, "Filter test", &bytes).unwrap();

        let audio = soundcraft_mix::render_range(opened.session(), Range::new(0, 24_000), 512);
        let fft_size = 8192;
        let spectrum = magnitude_db(&audio[0][12_000..], fft_size);
        let sample_rate = f64::from(opened.session().sample_rate.hz());
        notes.map(|(_, hz)| spectrum[(hz * fft_size as f64 / sample_rate).round() as usize])
    });

    assert!(legacy.iter().zip(low).all(|(default, explicit)| (default - explicit).abs() < 0.01), "legacy: {legacy:?}, low-pass: {low:?}");
    let separation_db = 12.0;
    assert!(low[0] > high[0].max(band[0]) + separation_db, "low tone: {low:?} {high:?} {band:?}");
    assert!(high[2] > low[2].max(band[2]) + separation_db, "high tone: {low:?} {high:?} {band:?}");
    assert!(band[1] > band[0].max(band[2]) + separation_db, "band-pass tones: {band:?}");
}
