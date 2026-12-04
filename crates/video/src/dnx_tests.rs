use crate::Movie;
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
fn dnxhd_mov_import_decodes_numbered_frames_and_reverse_seeks() {
    exercise_dnx_movie(1920, 1080, "dnxhd", "DNxHD", "yuv422p", &["-b:v", "36M"]);
}

#[test]
fn dnxhr_mov_import_preserves_two_rasters_during_forward_and_backward_seeks() {
    exercise_dnx_movie(320, 192, "dnxhr", "DNxHR LB", "yuv422p", &["-profile:v", "dnxhr_lb"]);
    exercise_dnx_movie(640, 352, "dnxhr", "DNxHR HQX", "yuv422p10le", &["-profile:v", "dnxhr_hqx"]);
}

fn exercise_dnx_movie(width: usize, height: usize, codec: &str, profile: &str, pixel_format: &str, encoder_options: &[&str]) {
    let ffmpeg = || Command::new("ffmpeg");
    let ffprobe = || Command::new("ffprobe");
    if !ffmpeg().args(["-hide_banner", "-encoders"]).output().is_ok_and(|output| String::from_utf8_lossy(&output.stdout).contains("dnxhd"))
        || !ffprobe().arg("-version").output().is_ok_and(|output| output.status.success())
    {
        eprintln!("skipping: this test needs FFmpeg's VC-3 encoder and FFprobe for generated fixture checks");
        return;
    }
    let dir = Fixture(std::env::temp_dir().join(format!("soundcraft-{codec}-{width}x{height}-{}", std::process::id())));
    std::fs::create_dir_all(&dir.0).unwrap();
    let original = dir.0.join("numbered-original.yuv");
    let path = dir.0.join("numbered-fixture.mov");
    const COUNT: usize = 4;
    let pixels = width * height;
    let tile = width / 16;
    // Original limited-range Y′CbCr with neutral chroma and a binary frame number in the top row.
    let mut raw = Vec::with_capacity(COUNT * pixels * 2);
    for index in 0..COUNT {
        raw.extend((0..pixels).map(|pixel| {
            let (x, y) = (pixel % width, pixel / width);
            if y < height / 8 && x < 3 * tile { if index & (1 << (x / tile)) == 0 { 24 } else { 226 } } else { (42 + index * 46) as u8 }
        }));
        raw.extend(std::iter::repeat_n(128, pixels));
    }
    std::fs::write(&original, raw).unwrap();
    let encoded = ffmpeg()
        .args(["-v", "error", "-y", "-f", "rawvideo", "-pix_fmt", "yuv422p", "-s", &format!("{width}x{height}"), "-r", "25", "-i"])
        .arg(&original)
        .args(["-c:v", "dnxhd", "-pix_fmt", pixel_format, "-threads:v", "1"])
        .args(encoder_options)
        .arg(&path)
        .output()
        .unwrap();
    assert!(encoded.status.success(), "{}", String::from_utf8_lossy(&encoded.stderr));
    let metadata = ffprobe()
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=codec_name,profile,width,height,pix_fmt,nb_frames",
            "-of",
            "default=nw=1",
        ])
        .arg(&path)
        .output()
        .unwrap();
    assert!(metadata.status.success());
    let metadata = String::from_utf8(metadata.stdout).unwrap();
    for field in [
        "codec_name=dnxhd".to_owned(),
        format!("width={width}"),
        format!("height={height}"),
        format!("pix_fmt={pixel_format}"),
        format!("nb_frames={COUNT}"),
    ] {
        assert!(metadata.contains(&field), "{metadata}");
    }
    assert!(metadata.to_ascii_lowercase().contains(&format!("profile={}", profile.to_ascii_lowercase())), "{metadata}");
    let times = ffprobe()
        .args(["-v", "error", "-select_streams", "v:0", "-show_entries", "frame=best_effort_timestamp_time", "-of", "csv=p=0"])
        .arg(&path)
        .output()
        .unwrap();
    assert!(times.status.success());
    let times = String::from_utf8(times.stdout)
        .unwrap()
        .lines()
        .filter(|line| !line.is_empty())
        .map(|line| line.trim_end_matches(',').parse::<f64>().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(times.len(), COUNT);
    let reference =
        ffmpeg().args(["-v", "error", "-i"]).arg(&path).args(["-threads", "1", "-f", "rawvideo", "-pix_fmt", "gray", "-"]).output().unwrap();
    assert!(reference.status.success(), "{}", String::from_utf8_lossy(&reference.stderr));
    assert_eq!(reference.stdout.len(), COUNT * pixels);
    let open = || Movie::open_source(Arc::new(std::fs::File::open(&path).unwrap())).unwrap();
    let mut playback = open();
    let info = playback.info();
    assert!(info.decodable && info.quicktime);
    assert_eq!(info.codec, codec);
    assert!(info.codec_detail.starts_with(profile), "{}", info.codec_detail);
    assert_eq!((info.width, info.height, info.frame_count), (width as u32, height as u32, COUNT));
    let inspect = |movie: &mut Movie, index: usize| {
        let frame = movie.frame_at(times[index] + 0.005).unwrap();
        assert_eq!(frame.index, index);
        assert!((frame.time - times[index]).abs() < 1e-8);
        assert_eq!((frame.width, frame.height), (width as u32, height as u32));
        let center = (height / 2) * width + width / 2;
        assert!(frame.rgba[4 * center].abs_diff(reference.stdout[pixels * index + center]) <= 3);
        for bit in 0..3 {
            let pixel = (height / 16) * width + bit * tile + tile / 2;
            assert_eq!(frame.rgba[pixel * 4] > 128, index & (1 << bit) != 0);
        }
    };
    for index in 0..COUNT {
        inspect(&mut playback, index);
    }
    let mut scrub = open();
    for index in [3, 1, 2, 0] {
        inspect(&mut scrub, index);
    }
    eprintln!("Verified {profile} {width}x{height} ({pixel_format}), {COUNT} numbered frames, FFprobe PTS {times:?}");
}
