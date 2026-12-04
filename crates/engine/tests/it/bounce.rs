//! Bounces stream the main mix or a bus to their file, exactly as rendered in memory.

use craft_audio::{BitDepth, EncodeOptions};

use soundcraft_engine::io::{Bounce, bounce_stems};
use soundcraft_model::FileFormat;
use soundcraft_time::Range;
use std::path::PathBuf;

fn routed_bounce_fixture() -> (soundcraft_engine::Engine, soundcraft_model::BusId) {
    use soundcraft_model::{ChannelFormat, Clip, Route, TrackKind};
    let mut engine = soundcraft_engine::Engine::default();
    let session = engine.session_mut();
    let bus = session.add_bus("Dialogue Bus", ChannelFormat::Mono);
    for (name, level, route) in [("Dialogue", -0.5, Route::Bus(bus)), ("Music", 0.25, Route::Main)] {
        let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some(name));
        session.track_mut(track).unwrap().mixer.output = route;
        let source = soundcraft_engine::io::add_source(
            session,
            name,
            craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![level; 4800]] },
            None,
            FileFormat::Wav,
        );
        let clip = Clip::audio(session.new_clip_id(), name, source, 0, 0, 4800);
        soundcraft_engine::edit::place_clip(session, track, clip);
    }
    (engine, bus)
}

#[test]
fn companion_mp3_encodes_the_same_render_and_reports_publication_independently() {
    use craft_audio::EncodeFormat;
    use serde_json::json;
    use soundcraft_model::{ChannelFormat, Clip, TrackKind};

    let dir = scratch("bounce-companion");
    let dry = dir.join("Reference.wav");
    let master = dir.join("Delivery.wav");
    let companion = master.with_extension("mp3");
    let mut engine = soundcraft_engine::Engine::default();
    let session = engine.session_mut();
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Chirp"));
    let signal: Vec<f32> = (0..12_000)
        .map(|i| {
            let t = f64::from(i) / 48_000.0;
            let phase = std::f64::consts::TAU * (230.0 + 4000.0 * t) * t;
            (phase.sin() * (std::f64::consts::PI * t / 0.25).sin() * 0.4) as f32
        })
        .collect();
    let audio = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![signal.clone(), signal.iter().map(|sample| -sample * 0.7).collect()] };
    let source = soundcraft_engine::io::add_source(session, "Chirp", audio, None, FileFormat::Wav);
    let clip = Clip::audio(session.new_clip_id(), "Chirp", source, 0, 0, 12_000);
    soundcraft_engine::edit::place_clip(session, track, clip);

    let mut passes = Vec::new();
    for (path, companion_mp3) in [(&dry, false), (&master, true)] {
        let mut job = soundcraft_engine::cmd::bounce_job(
            &engine,
            &json!({"path": path, "bit_depth": "32f", "sample_rate": 48000, "start": 0, "end": 12000, "companion_mp3": companion_mp3}),
        )
        .unwrap();
        let mut blocks = 0;
        let delivery = loop {
            if let Some(delivery) = job.step_delivery(|| {
                blocks += 1;
                false
            }) {
                break delivery;
            }
        };
        assert!(delivery.master.result.is_ok());
        assert_eq!(delivery.companion.is_some_and(|file| file.result.is_ok()), companion_mp3);
        passes.push(blocks);
    }
    assert!(passes[0] > 1);
    assert_eq!(passes[0], passes[1]);

    let master_bytes = std::fs::read(&master).unwrap();
    assert_eq!(master_bytes, std::fs::read(&dry).unwrap());
    let (master_info, master_pcm) = craft_audio::decode(&master_bytes, Some("wav")).unwrap();
    assert_eq!((master_info.sample_rate, master_info.channels, master_info.frames), (48_000, 2, 12_000));
    let mp3_bytes = std::fs::read(&companion).unwrap();
    let expected_mp3 = craft_audio::encode(&master_pcm, &EncodeOptions::new(EncodeFormat::Mp3)).unwrap();
    let (mp3_info, mp3_pcm) = craft_audio::decode(&mp3_bytes, Some("mp3")).unwrap();
    let (_, expected_pcm) = craft_audio::decode(&expected_mp3, Some("mp3")).unwrap();
    assert_eq!((mp3_info.sample_rate, mp3_info.channels), (48_000, 2));
    assert_eq!(mp3_pcm.channels, expected_pcm.channels);
    let priming = u64::from(craft_audio::mp3::DELAY);
    assert_eq!(mp3_info.frames, (master_info.frames + priming).div_ceil(1152) * 1152);
    let correlation = |delay: usize| master_pcm.channels[0].iter().zip(&mp3_pcm.channels[0][delay..]).step_by(4).map(|(a, b)| a * b).sum::<f32>();
    let delay = (0..2200).max_by(|&a, &b| correlation(a).total_cmp(&correlation(b))).unwrap();
    assert!(delay.abs_diff(priming as usize) <= 1, "decoded alignment was {delay} samples");
    assert!(correlation(delay) > correlation(0) * 2.0);

    let blocked = dir.join("Blocked.wav");
    let blocked_mp3 = blocked.with_extension("mp3");
    std::fs::create_dir(&blocked_mp3).unwrap();
    std::fs::write(blocked_mp3.join("keep"), b"unrelated data").unwrap();
    let report = engine
        .execute(
            "file.bounce_mix",
            &json!({"path": blocked, "bit_depth": "32f", "sample_rate": 48000, "start": 0, "end": 12000, "companion_mp3": true}),
        )
        .unwrap();
    assert_eq!(report["status"], "partial_failure");
    assert_eq!(report["files"][0]["status"], "written");
    assert_eq!(report["files"][0]["companion_mp3"], false);
    assert_eq!(report["files"][1]["status"], "failed");
    assert_eq!(report["files"][1]["companion_mp3"], true);
    assert_eq!(report["files"][1]["path"], json!(blocked_mp3));
    assert_eq!(std::fs::read(blocked).unwrap(), master_bytes);
    assert_eq!(std::fs::read(blocked_mp3.join("keep")).unwrap(), b"unrelated data");
    assert!(std::fs::read_dir(&dir).unwrap().all(|entry| !entry.unwrap().file_name().to_string_lossy().ends_with(".part")));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_saved_bounce_preset_applies_to_a_new_destination_after_reopening_the_project() {
    use serde_json::json;

    let dir = scratch("bounce-saved-preset");
    let project = dir.join("Project.scraft");
    let delivery = dir.join("Fresh name.aiff");
    let (mut engine, bus) = routed_bounce_fixture();
    let settings = json!({"format": "aif", "source": bus, "bit_depth": "16", "sample_rate": 44100, "sum_mono": true, "pad_to_frame": false, "normalize": false, "dither": false, "import_back": true});
    let preset = json!({"name": "Dialogue review", "settings": settings});
    engine.execute("session.bounce_preset_save", &preset).unwrap();
    assert!(engine.execute("session.bounce_preset_save", &preset).is_err());
    engine.execute("session.save_as", &json!({"path": project})).unwrap();

    let mut reopened = soundcraft_engine::Engine::default();
    reopened.execute("session.open", &json!({"path": project})).unwrap();
    assert_eq!(reopened.execute("session.bounce_presets", &json!({})).unwrap()["names"], json!(["Dialogue review"]));
    assert_eq!(reopened.execute("session.bounce_preset_recall", &json!({"name": "Dialogue review"})).unwrap()["settings"], settings);
    reopened.execute("file.bounce_mix", &json!({"path": delivery, "preset": "Dialogue review", "start": 0, "end": 4800})).unwrap();
    let (info, decoded) = craft_audio::decode(&std::fs::read(&delivery).unwrap(), Some("aiff")).unwrap();
    assert_eq!((info.sample_format, info.sample_rate, info.channels, info.frames), (craft_audio::SampleFormat::Int16, 44_100, 1, 4410));
    let expected_level = -0.5 * soundcraft_dsp::db_to_gain(-3.0);
    assert!((decoded.channels[0][2205] - expected_level).abs() < 0.000_2);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn named_bounce_sources_report_isolated_files_and_clean_up_only_the_failed_output() {
    use serde_json::json;

    let dir = scratch("bounce-named-sources");
    let base = dir.join("Delivery.wav");
    let main = dir.join("Delivery - Program.wav");
    let blocked = dir.join("Delivery - Blocked.wav");
    let dialogue = dir.join("Delivery - Spoken.wav");
    std::fs::create_dir(&blocked).unwrap();
    std::fs::write(blocked.join("keep"), b"unrelated data").unwrap();
    let (mut engine, bus) = routed_bounce_fixture();
    let previous = engine.session_arc();
    let result = engine
        .execute(
            "file.bounce_mix",
            &json!({
                "path": base, "sample_rate": 44100, "bit_depth": "32f", "start": 120, "end": 2520,
                "sources": [{"name": "Program", "source": "main"}, {"name": "Blocked", "source": "Dialogue Bus"}, {"name": "Spoken", "source": bus}]
            }),
        )
        .unwrap();
    assert_eq!(result["status"], "partial_failure");
    assert_eq!((result["written"].as_u64(), result["failed"].as_u64()), (Some(2), Some(1)));
    let files = result["files"].as_array().unwrap();
    assert_eq!(files.iter().map(|file| file["status"].as_str().unwrap()).collect::<Vec<_>>(), ["written", "failed", "written"]);
    assert_eq!(files[1]["path"], json!(blocked));
    assert!(files[1]["error"].as_str().is_some_and(|error| error.contains("Delivery - Blocked.wav")));
    assert_eq!(std::fs::read(blocked.join("keep")).unwrap(), b"unrelated data");
    assert!(!base.exists());
    assert!(std::fs::read_dir(&dir).unwrap().all(|entry| !entry.unwrap().file_name().to_string_lossy().ends_with(".part")));

    let decode = |path: &PathBuf| craft_audio::decode(&std::fs::read(path).unwrap(), Some("wav")).unwrap();
    let (main_info, main_audio) = decode(&main);
    let (bus_info, bus_audio) = decode(&dialogue);
    assert_eq!((main_info.sample_rate, main_info.frames, main_info.channels), (44_100, 2205, 2));
    assert_eq!((bus_info.sample_rate, bus_info.frames, bus_info.channels), (44_100, 2205, 1));
    assert!(main_audio.channels.iter().all(|channel| channel[1000] > 0.1));
    assert!(bus_audio.channels[0][1000] < -0.3);
    assert!(std::sync::Arc::ptr_eq(&previous, &engine.session_arc()));

    let cancel_base = dir.join("Cancelled.wav");
    let partial = dir.join("Cancelled - Program.wav.part");
    let mut job = soundcraft_engine::cmd::bounce_batch_job(
        &engine,
        &json!({"path": cancel_base, "sources": [{"name": "Program", "source": "main"}, {"name": "Voice", "source": bus}]}),
    )
    .unwrap()
    .unwrap();
    assert!(!job.step(|| false));
    assert!(partial.is_file());
    assert!(job.into_reports().iter().all(|report| matches!(report.outcome, soundcraft_engine::cmd::BounceFileOutcome::Cancelled)));
    assert!(!partial.exists() && !dir.join("Cancelled - Voice.wav").exists());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn bounce_changes_delivery_rate_without_changing_duration_pitch_or_timecode() {
    use serde_json::json;
    use soundcraft_model::{ChannelFormat, Clip, TrackKind};

    let dir = scratch("bounce-delivery-rate");
    let mut engine = soundcraft_engine::Engine::default();
    let session = engine.session_mut();
    session.timecode_start = 48_000 * 9;
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Tone"));
    let signal: Vec<f32> = (0..48_000).map(|i| (std::f64::consts::TAU * 440.0 * f64::from(i) / 48_000.0).sin() as f32 * 0.5).collect();
    let source = soundcraft_engine::io::add_source(
        session,
        "Generated tone",
        craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![signal] },
        None,
        FileFormat::Wav,
    );
    let clip = Clip::audio(session.new_clip_id(), "Tone", source, 0, 101, 48_000);
    soundcraft_engine::edit::place_clip(session, track, clip);
    let range = Range::new(101, 48_101);
    let source_mix = soundcraft_mix::render_range(engine.session(), range, 1024);
    let expected = soundcraft_dsp::offline::resample(&source_mix, 48_000, 44_100);
    for normalize in [false, true] {
        let path = dir.join(if normalize { "Normalized.wav" } else { "Mix.wav" });
        let result = engine
            .execute(
                "file.bounce_mix",
                &json!({"path": path, "sample_rate": 44100, "start": range.start, "end": range.end, "bit_depth": "32f", "normalize": normalize}),
            )
            .unwrap();
        assert_eq!(result["sample_rate"], 44_100);
        assert_eq!(result["frames"], 44_100);
        let bytes = std::fs::read(&path).unwrap();
        let (info, audio) = craft_audio::decode(&bytes, Some("wav")).unwrap();
        assert_eq!((info.sample_rate, info.frames, audio.frames()), (44_100, 44_100, 44_100));
        assert_eq!(info.bwf.unwrap().time_reference, 9 * 44_100 + 93);
        let cycles = audio.channels[0].windows(2).filter(|pair| pair[0] < 0.0 && pair[1] >= 0.0).count();
        assert!(cycles.abs_diff(440) <= 1, "decoded {cycles} cycles in one second");
        if normalize {
            assert!((audio.peak() - soundcraft_dsp::db_to_gain(-0.1)).abs() < 1e-6);
        } else {
            assert_eq!(audio.channels, expected);
        }
    }
    assert_eq!(engine.session().sample_rate.hz(), 48_000);
    let rejected = dir.join("Unsupported.mp3");
    assert!(engine.execute("file.bounce_mix", &json!({"path": rejected, "sample_rate": 96000})).is_err());
    assert!(!rejected.exists() && !dir.join("Unsupported.mp3.part").exists());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn float_bounce_preserves_headroom_and_reports_the_written_levels() {
    let mut e = soundcraft_engine::Engine::default();
    let sr = e.session().sample_rate.hz();
    let frames = sr as usize + 17;
    let samples: Vec<f32> = (0..frames).map(|i| 1.5 * (std::f32::consts::TAU * 440.0 * i as f32 / sr as f32).sin()).collect();
    let audio = craft_audio::AudioBuffer { sample_rate: sr, channels: vec![samples.clone(), samples] };
    let s = e.session_mut();
    // A new track has no inserts, so no limiter can mask encoder clipping.
    let track = s.add_track(soundcraft_model::TrackKind::Audio, soundcraft_model::ChannelFormat::Stereo, Some("Headroom"));
    let source = soundcraft_engine::io::add_source(s, "headroom", audio, None, FileFormat::Wav);
    let clip = soundcraft_model::Clip::audio(s.new_clip_id(), "headroom", source, 0, 0, frames as i64);
    soundcraft_engine::edit::place_clip(s, track, clip);
    let mix = soundcraft_mix::render_range(e.session(), Range::new(0, frames as i64), 1024);
    assert!(soundcraft_dsp::offline::peak(&mix) > 1.0);
    let dir = scratch("bounce-float-headroom");
    for extension in ["wav", "aiff"] {
        for normalize in [false, true] {
            let path = dir.join(format!("Mix.{extension}"));
            let result = e
                .execute(
                    "file.bounce_mix",
                    &serde_json::json!({
                        "path": path, "bit_depth": "32f", "dither": false, "normalize": normalize,
                        "start": 0, "end": frames,
                    }),
                )
                .unwrap();
            let bytes = std::fs::read(&path).unwrap();
            let (_, file) = craft_audio::decode(&bytes, None).unwrap();
            let mut expected = mix.clone();
            if normalize {
                soundcraft_dsp::offline::normalize(&mut expected, -0.1, false);
                assert!(file.peak() < 1.0);
            } else {
                assert!(file.peak() > 1.0, "{extension}: headroom was clipped");
            }
            assert_eq!(file.channels, expected, "{extension}, normalize={normalize}");
            let mut meter = soundcraft_dsp::meter::LoudnessMeter::new(sr as f32, file.channels.len());
            meter.process(&file.channels, file.frames());
            for (key, value) in [
                ("peak_db", soundcraft_dsp::offline::peak_db(&file.channels)),
                ("lufs", meter.integrated_lufs()),
                ("true_peak_db", meter.true_peak_db()),
            ] {
                assert_eq!(result[key].as_f64(), Some(f64::from(value)), "{extension}, normalize={normalize}, {key}");
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("soundcraft-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn an_integer_bounce_reports_the_levels_of_the_clipped_file() {
    let mut e = soundcraft_engine::Engine::default();
    let sr = e.session().sample_rate.hz();
    let frames = sr as usize;
    let samples: Vec<f32> = (0..frames).map(|i| 1.5 * (std::f32::consts::TAU * 440.0 * i as f32 / sr as f32).sin()).collect();
    let audio = craft_audio::AudioBuffer { sample_rate: sr, channels: vec![samples.clone(), samples] };
    let s = e.session_mut();
    let track = s.add_track(soundcraft_model::TrackKind::Audio, soundcraft_model::ChannelFormat::Stereo, Some("Hot"));
    let source = soundcraft_engine::io::add_source(s, "hot", audio, None, FileFormat::Wav);
    let clip = soundcraft_model::Clip::audio(s.new_clip_id(), "hot", source, 0, 0, frames as i64);
    soundcraft_engine::edit::place_clip(s, track, clip);
    let mix = soundcraft_mix::render_range(e.session(), Range::new(0, frames as i64), 1024);
    assert!(soundcraft_dsp::offline::peak(&mix) > 1.0);
    let dir = scratch("bounce-int-clipped");
    let path = dir.join("Mix.wav");
    let r = e.execute("file.bounce_mix", &serde_json::json!({"path": path, "bit_depth": 16, "dither": false, "start": 0, "end": frames})).unwrap();
    let (_, file) = craft_audio::decode(&std::fs::read(&path).unwrap(), None).unwrap();
    assert!(file.peak() <= 1.0);
    let mut meter = soundcraft_dsp::meter::LoudnessMeter::new(sr as f32, file.channels.len());
    meter.process(&file.channels, file.frames());
    for (key, value, tolerance) in [
        ("peak_db", soundcraft_dsp::offline::peak_db(&file.channels), 0.01),
        ("lufs", meter.integrated_lufs(), 0.05),
        ("true_peak_db", meter.true_peak_db(), 0.05),
    ] {
        let reported = r[key].as_f64().unwrap();
        assert!((reported - f64::from(value)).abs() < tolerance, "{key}: reported {reported}, file {value}");
    }
    assert!(r["peak_db"].as_f64().unwrap() <= 0.0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn bounces_write_exactly_the_mix_and_report_its_levels() {
    let e = soundcraft_engine::demo::demo_engine();
    let s = e.session();
    let dir = scratch("bounce-exact");
    let path = dir.join("Mix.wav");
    let r = Range::new(s.sample_rate.samples(10.0) + 7, s.sample_rate.samples(13.0));
    let opts = EncodeOptions::new(craft_audio::EncodeFormat::Wav).with_bit_depth(BitDepth::Float32);
    let verb = s.bus_by_name("Verb").unwrap().id;
    for bus in [None, Some(verb)] {
        let mut mix = match bus {
            Some(b) => soundcraft_mix::render_bus(s, b, r, 1024),
            None => soundcraft_mix::render_range(s, r, 1024),
        };
        assert!(mix.iter().flatten().any(|v| v.abs() > 1e-3), "{bus:?}");
        for normalize in [false, true] {
            let mut bounce = Bounce::new(e.session_arc(), &path, r, &opts, bus, normalize, false).unwrap();
            let mut progress = vec![bounce.progress()];
            let done = loop {
                if let Some(done) = bounce.step(|| false).unwrap() {
                    break done;
                }
                progress.push(bounce.progress());
            };
            let last = progress[progress.len() - 1];
            assert!(progress.len() > 100 && progress.is_sorted() && progress[0] < 0.01 && last > 0.99 && last <= 1.0, "{progress:?}");
            if normalize {
                soundcraft_dsp::offline::normalize(&mut mix, -0.1, false);
            }
            let bytes = std::fs::read(&path).unwrap();
            let (_, file) = craft_audio::decode(&bytes, None).unwrap();
            assert_eq!(file.channels, mix, "{bus:?} normalize: {normalize}");
            let mut lm = soundcraft_dsp::meter::LoudnessMeter::new(s.sample_rate.as_f64() as f32, mix.len());
            lm.process(&mix, mix[0].len());
            let levels = (soundcraft_dsp::offline::peak_db(&mix), lm.integrated_lufs(), lm.true_peak_db());
            assert_eq!((done.bytes, (done.peak_db, done.lufs, done.true_peak_db)), (bytes.len() as u64, levels));
        }
    }
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_bounce_too_big_for_its_format_fails_and_keeps_the_old_file() {
    let e = soundcraft_engine::demo::demo_engine();
    let s = e.session();
    let dir = scratch("bounce-too-big");
    let path = dir.join("Mix.aif");
    std::fs::write(&path, b"old").unwrap();
    let opts = EncodeOptions::new(craft_audio::EncodeFormat::Aiff).with_bit_depth(BitDepth::Float32);
    let err = Bounce::new(e.session_arc(), &path, Range::new(0, s.sample_rate.samples(3.9 * 3600.0)), &opts, None, false, false).err().unwrap();
    assert!(err.to_string().contains("4 GiB"), "{err}");
    assert_eq!(std::fs::read(&path).unwrap(), b"old");
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    let err = bounce_stems(&e, &dir.to_string_lossy(), Range::new(0, s.sample_rate.samples(4.1 * 3600.0)), &opts).unwrap_err();
    assert!(err.to_string().contains("4 hours"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A WAV bounce is a Broadcast Wave stamped with where it starts on the session's timecode (`bext`
/// TimeReference, samples since midnight), as other DAWs write it, so post tools can place it.
#[test]
fn wav_bounces_carry_their_timecode_position_as_a_bwf_time_reference() {
    let mut e = soundcraft_engine::demo::demo_engine();
    let sr = u64::from(e.session().sample_rate.hz());
    // The session starts at 01:00:00:00; the bounce at 2 s into it.
    e.session_mut().timecode_start = (3600 * sr) as i64;
    let (start, end) = (2 * sr, 3 * sr);
    let dir = scratch("bounce-bext");
    let stamp = |path: &std::path::Path| {
        let ext = path.extension().and_then(|x| x.to_str());
        craft_audio::probe(&std::fs::read(path).unwrap(), ext).unwrap().bwf.map(|b| b.time_reference)
    };
    let mix = dir.join("Mix.wav");
    e.execute("file.bounce_mix", &serde_json::json!({"path": mix, "start": start, "end": end})).unwrap();
    assert_eq!(stamp(&mix), Some(3600 * sr + start), "mix");
    let stems = dir.join("stems");
    let files = e.execute("file.bounce_stems", &serde_json::json!({"dir": stems, "start": start, "end": end})).unwrap();
    let files = files["files"].as_array().unwrap();
    assert!(!files.is_empty());
    for f in files {
        let f = std::path::PathBuf::from(f.as_str().unwrap());
        assert_eq!(stamp(&f), Some(3600 * sr + start), "{}", f.display());
    }
    // A session that starts at zero still says where the bounce starts.
    e.session_mut().timecode_start = 0;
    e.execute("file.bounce_mix", &serde_json::json!({"path": mix, "start": start, "end": end})).unwrap();
    assert_eq!(stamp(&mix), Some(start));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn dropping_an_unfinished_bounce_cancels_it_and_keeps_the_old_file() {
    let e = soundcraft_engine::demo::demo_engine();
    let dir = scratch("bounce-cancel");
    let path = dir.join("Mix.wav");
    std::fs::write(&path, b"old").unwrap();
    let mut bounce = Bounce::new(e.session_arc(), &path, Range::new(0, 48_000), &EncodeOptions::default(), None, false, false).unwrap();
    assert_eq!(bounce.step(|| false).unwrap(), None);
    assert!(dir.join("Mix.wav.part").exists());
    drop(bounce);
    assert_eq!(std::fs::read(&path).unwrap(), b"old");
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

const PINNED: [[u32; 3]; 2] = [[0xc195_6706, 0xc093_0031, 0xc093_0031], [0xc162_e790, 0xbdcc_ccbf, 0xbdcc_ccbf]];

#[test]
fn demo_bounce_levels_are_pinned() {
    let mut e = soundcraft_engine::demo::demo_engine();
    let dir = scratch("bounce-demo-pinned");
    let mut got = Vec::new();
    for (name, extra) in [("Mix.wav", serde_json::json!({})), ("Norm.wav", serde_json::json!({"normalize": true, "bit_depth": 16}))] {
        let path = dir.join(name);
        let mut p = serde_json::json!({"path": path, "start": 1_296_000, "end": 1_440_000});
        if let (Some(m), Some(x)) = (p.as_object_mut(), extra.as_object()) {
            m.extend(x.clone());
        }
        let r = e.execute("file.bounce_mix", &p).unwrap();
        assert!(std::fs::metadata(&path).unwrap().len() > 44, "{name} has audio");
        let level = |k: &str| r[k].as_f64().unwrap() as f32;
        got.push([level("lufs"), level("true_peak_db"), level("peak_db")]);
    }
    let _ = std::fs::remove_dir_all(&dir);
    for (g, pin) in got.iter().zip(PINNED) {
        assert!(g.iter().zip(pin).all(|(v, p)| (v - f32::from_bits(p)).abs() < 1e-3), "{got:?}");
    }
}
