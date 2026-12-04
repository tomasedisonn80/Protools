use crate::Engine;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;

struct Fixture(PathBuf);

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn op1a_movie_import_keeps_numbered_picture_and_embedded_pcm_aligned() {
    let ffmpeg = || Command::new("ffmpeg");
    if !ffmpeg().arg("-version").output().is_ok_and(|output| output.status.success())
        || !Command::new("ffprobe").arg("-version").output().is_ok_and(|output| output.status.success())
    {
        eprintln!("skipping: FFmpeg and FFprobe are needed to generate and check the fixture");
        return;
    }
    let fixture = Fixture(crate::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-OP1a-import").unwrap());
    let picture_input = fixture.0.join("original-numbers.yuv");
    let left_input = fixture.0.join("original-left.wav");
    let right_input = fixture.0.join("original-right.wav");
    let movie_path = fixture.0.join("numbered-with-embedded-pcm.mxf");
    const SIDE: usize = 64;
    const PIXELS: usize = SIDE * SIDE;
    const FRAMES: usize = 12;
    const PER_FRAME: usize = 1920;
    let cues = [(4 * PER_FRAME + 53, 0.5), (7 * PER_FRAME + 97, -0.375)];
    // Original luma sequence with the binary frame number drawn into a row of blocks.
    let mut picture = Vec::new();
    for frame in 0..FRAMES {
        picture.extend((0..PIXELS).map(|pixel| {
            let (x, y) = (pixel % SIDE, pixel / SIDE);
            if y < 16 && x < 32 { if frame & (1 << (x / 8)) == 0 { 24 } else { 225 } } else { (36 + frame * 14) as u8 }
        }));
        picture.extend(std::iter::repeat_n(128, PIXELS / 2));
    }
    std::fs::write(&picture_input, picture).unwrap();
    for (path, (cue, amplitude)) in [(&left_input, cues[0]), (&right_input, cues[1])] {
        let mut channel = vec![0.0; FRAMES * PER_FRAME];
        channel[cue..cue + 12].fill(amplitude);
        let pcm = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![channel] };
        let data = craft_audio::encode(&pcm, &craft_audio::EncodeOptions::new(craft_audio::EncodeFormat::Wav)).unwrap();
        std::fs::write(path, data).unwrap();
    }
    let encoded = ffmpeg()
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "rawvideo",
            "-pixel_format",
            "yuv420p",
            "-video_size",
            "64x64",
            "-framerate",
            "25",
            "-i",
        ])
        .arg(&picture_input)
        .arg("-i")
        .arg(&left_input)
        .arg("-i")
        .arg(&right_input)
        .args([
            "-map",
            "0:v",
            "-map",
            "1:a",
            "-map",
            "2:a",
            "-c:v",
            "prores_ks",
            "-profile:v",
            "2",
            "-threads:v",
            "1",
            "-c:a",
            "pcm_s24le",
            "-f",
            "mxf",
        ])
        .arg(&movie_path)
        .output()
        .unwrap();
    assert!(encoded.status.success(), "{}", String::from_utf8_lossy(&encoded.stderr));
    let probe = Command::new("ffprobe")
        .args(["-v", "error", "-show_entries", "stream=codec_name,codec_type,channels,sample_rate:format=format_name", "-of", "json"])
        .arg(&movie_path)
        .output()
        .unwrap();
    assert!(probe.status.success());
    let metadata: Value = serde_json::from_slice(&probe.stdout).unwrap();
    assert_eq!(metadata["format"]["format_name"], "mxf");
    let streams = metadata["streams"].as_array().unwrap();
    assert_eq!(streams.len(), 3);
    assert_eq!(streams[0]["codec_name"], "prores");
    for audio in &streams[1..] {
        assert_eq!(audio["codec_name"], "pcm_s24le");
        assert_eq!(audio["channels"], 1);
        assert_eq!(audio["sample_rate"], "48000");
    }
    let timeline = Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", "v:0", "-show_entries", "frame=best_effort_timestamp_time", "-of", "csv=p=0"])
        .arg(&movie_path)
        .output()
        .unwrap();
    assert!(timeline.status.success());
    let times = String::from_utf8(timeline.stdout).unwrap();
    let times = times.lines().filter(|line| !line.is_empty()).map(|line| line.trim_end_matches(',').parse::<f64>().unwrap()).collect::<Vec<_>>();
    assert_eq!(times.len(), FRAMES);
    let original = std::fs::read(&movie_path).unwrap();
    let mut engine = Engine::default();
    let at = 9600;
    let result = engine.execute("file.import_video", &json!({"path":movie_path,"at":at,"import_audio":true})).unwrap();
    assert!(result["audio_error"].is_null(), "{result}");
    assert_eq!(result["video"]["length"], FRAMES * PER_FRAME);
    assert_eq!(result["audio"]["channels"], 2);
    let session = engine.session();
    let video = &session.track(soundcraft_model::TrackId(result["video"]["track"].as_u64().unwrap())).unwrap().clips()[0];
    let audio = &session.track(soundcraft_model::TrackId(result["audio"]["track"].as_u64().unwrap())).unwrap().clips()[0];
    assert_eq!(audio.range(), video.range());
    assert_eq!(video.start, at);
    let clip = session.video(video.video_source().unwrap()).unwrap();
    assert_eq!(std::path::Path::new(&clip.path), movie_path.canonicalize().unwrap().as_path());
    let mut movie = soundcraft_video::Movie::open_source(Arc::new(std::fs::File::open(&clip.path).unwrap())).unwrap();
    let pcm = &session.pool.get(audio.source().unwrap()).unwrap().buffer;
    assert_eq!(pcm.sample_rate, 48_000);
    for (channel, (cue, amplitude)) in cues.into_iter().enumerate() {
        let decoded = ffmpeg()
            .args(["-hide_banner", "-loglevel", "error", "-i"])
            .arg(&movie_path)
            .args(["-map", &format!("0:a:{channel}"), "-f", "f32le", "-"])
            .output()
            .unwrap();
        assert!(decoded.status.success());
        let expected = decoded.stdout.chunks_exact(4).map(|sample| f32::from_le_bytes(sample.try_into().unwrap())).collect::<Vec<_>>();
        assert_eq!(expected.len(), FRAMES * PER_FRAME);
        assert_eq!(expected.iter().position(|value| value.abs() > 0.125), Some(cue));
        assert!((expected[cue] - amplitude).abs() < 1e-5);
        assert_eq!(pcm.channels[channel], expected);
        let frame_number = cue / PER_FRAME;
        let frame = movie.frame_at(cue as f64 / 48_000.0).unwrap();
        assert_eq!(frame.index, frame_number);
        assert!((frame.time - times[frame_number]).abs() < 1e-8);
        for bit in 0..4 {
            let rgba = 4 * (8 * SIDE + bit * 8 + 4);
            assert_eq!(frame.rgba[rgba] > 128, frame_number & (1 << bit) != 0);
        }
        eprintln!("PCM channel {} onset {} aligns with picture {} at {:.3}s", channel + 1, at + cue as i64, frame.index, frame.time);
    }
    engine.execute("edit.undo", &json!({})).unwrap();
    assert!(engine.session().videos.is_empty() && engine.session().tracks.is_empty());
    assert_eq!(std::fs::read(movie_path).unwrap(), original);
}
