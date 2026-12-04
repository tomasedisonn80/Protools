use crate::Engine;
use serde_json::json;
use soundcraft_model::{ChannelFormat, Clip, FileFormat, SourceId, TrackId, TrackKind};
use soundcraft_time::FrameRate;
use std::path::PathBuf;
use std::process::Command;

struct Fixture(PathBuf);

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn edited_movie_delivery_keeps_picture_cuts_and_pcm_cue_aligned() {
    let ffmpeg = || Command::new("ffmpeg");
    let ffprobe = || Command::new("ffprobe");
    if !ffmpeg().arg("-version").output().is_ok_and(|output| output.status.success())
        || !ffprobe().arg("-version").output().is_ok_and(|output| output.status.success())
    {
        eprintln!("skipping: FFmpeg and FFprobe are needed to independently inspect the delivery");
        return;
    }
    let dir = Fixture(crate::autosave::create_unique_folder(&std::env::temp_dir(), "sc-edited-movie-delivery").unwrap());
    let input = dir.0.join("Numbered source.mp4");
    let output = dir.0.join("Picture edit.mov");
    // Original synthetic frames with their binary ordinal drawn into the upper four macroblocks.
    let source_movie = soundcraft_video::synth::h264_mp4_with(12, 3, 4, 2, 24, &|number, x, y| {
        let luma = if y == 0 { if number & (1 << x) != 0 { 225 } else { 36 } } else { 90 };
        [luma, 128, 128]
    })
    .unwrap();
    std::fs::write(&input, &source_movie).unwrap();
    let mut engine = Engine::default();
    engine.session_mut().frame_rate = FrameRate::Fps24;
    let imported = engine.execute("file.import_video", &json!({"path":input,"import_audio":false})).unwrap();
    let video = TrackId(imported["video"]["track"].as_u64().unwrap());
    let picture = SourceId(imported["video"]["source"].as_u64().unwrap());
    let session = engine.session_mut();
    session.track_mut(video).unwrap().playlist_mut().unwrap().clips.clear();
    // Two edited source ranges with a black interval between them.
    let first = session.new_clip_id();
    crate::edit::place_clip(session, video, Clip::video(first, "First cut", picture, 2_000, 4_000, 4_000));
    let second = session.new_clip_id();
    crate::edit::place_clip(session, video, Clip::video(second, "Second cut", picture, 10_000, 10_000, 6_000));
    let audio = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Reference cue"));
    let mut signal = vec![0.0; 96];
    signal[37..49].fill(0.7);
    let source = super::super::add_source(
        session,
        "Original cue",
        craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![signal] },
        None,
        FileFormat::Wav,
    );
    let cue = session.new_clip_id();
    // A sample-precise cue inside source picture number 6, not on a picture boundary.
    crate::edit::place_clip(session, audio, Clip::audio(cue, "Sync cue", source, 37, 12_173, 40));
    engine.execute("edit.select", &json!({"start":4_000,"end":16_000})).unwrap();
    let delivery = engine.execute(super::COMMAND, &json!({"path":output})).unwrap();
    assert_eq!(delivery["range"], json!({"start":4_000,"end":16_000}));
    assert_eq!(delivery["picture_frames"], 6);
    assert_eq!(delivery["audio_samples"], 12_000);
    let picture_data = ffmpeg()
        .args(["-v", "error", "-i"])
        .arg(&output)
        .args(["-map", "0:v:0", "-threads", "1", "-pix_fmt", "gray", "-f", "rawvideo", "-"])
        .output()
        .unwrap();
    assert!(picture_data.status.success(), "{}", String::from_utf8_lossy(&picture_data.stderr));
    const WIDTH: usize = 64;
    const HEIGHT: usize = 32;
    assert_eq!(picture_data.stdout.len(), 6 * WIDTH * HEIGHT);
    let expected = [Some(1), Some(2), None, Some(5), Some(6), Some(7)];
    for (frame, expected) in picture_data.stdout.chunks_exact(WIDTH * HEIGHT).zip(expected) {
        if let Some(number) = expected {
            assert!(frame[24 * WIDTH + 32] > 45);
            for bit in 0..4 {
                assert_eq!(frame[8 * WIDTH + bit * 16 + 8] > 128, number & (1 << bit) != 0);
            }
        } else {
            assert!(frame.iter().all(|&luma| luma < 20), "the edit gap must be black");
        }
    }
    let timed = ffprobe()
        .args(["-v", "error", "-select_streams", "v:0", "-show_entries", "frame=best_effort_timestamp_time", "-of", "csv=p=0"])
        .arg(&output)
        .output()
        .unwrap();
    assert!(timed.status.success());
    let times = String::from_utf8(timed.stdout).unwrap();
    let times = times.lines().filter(|line| !line.is_empty()).map(|line| line.trim_end_matches(',').parse::<f64>().unwrap()).collect::<Vec<_>>();
    assert_eq!(times.len(), expected.len());
    assert!(times.iter().enumerate().all(|(index, &pts)| (pts - index as f64 / 24.0).abs() < 1e-6));
    let audio_data = ffmpeg().args(["-v", "error", "-i"]).arg(&output).args(["-map", "0:a:0", "-ac", "1", "-f", "f32le", "-"]).output().unwrap();
    assert!(audio_data.status.success(), "{}", String::from_utf8_lossy(&audio_data.stderr));
    let pcm = audio_data.stdout.chunks_exact(4).map(|sample| f32::from_le_bytes(sample.try_into().unwrap())).collect::<Vec<_>>();
    assert_eq!(pcm.len(), 12_000);
    let onset = pcm.iter().position(|value| value.abs() > 0.12).unwrap();
    assert_eq!(onset, 12_173 - 4_000);
    let seconds = onset as f64 / 48_000.0;
    let frame = times.partition_point(|&pts| pts <= seconds) - 1;
    assert_eq!(expected[frame], Some(6));
    eprintln!("Delivered source frames {expected:?}, PCM cue at output sample {onset}, picture PTS {:.6}s", times[frame]);
    assert_eq!(std::fs::read(&input).unwrap(), source_movie);
}
