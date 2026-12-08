//! Original RIFF cue test media shared by the engine and desktop integration tests.

pub fn wave(rate: u32, labels: &[(u32, &str)], tempo: Option<f32>) -> Vec<u8> {
    render_wave(rate, labels, tempo, craft_audio::pcm_export::SampleFormat::Float32)
}

#[cfg(target_os = "linux")]
pub fn rex_fixture(root: &std::path::Path) -> std::path::PathBuf {
    let tool = std::env::var_os("SOUNDCRAFT_REX_CONVERTER").expect("set SOUNDCRAFT_REX_CONVERTER to Chirashi");
    let source = root.join("Native-fixture-input.wav");
    let output = root.join("Authored.rx2");
    let wave = render_wave(48_000, &[(0, "Kick"), (4800, "Snare"), (9632, "Hat")], Some(90.), craft_audio::pcm_export::SampleFormat::Int16);
    std::fs::write(&source, wave).unwrap();
    let result = std::process::Command::new(tool)
        .args(["--format", "rx2", "--tempo", "90", "--output-file"])
        .arg(&output)
        .arg("--input-file")
        .arg(&source)
        .output()
        .unwrap();
    assert!(result.status.success() && output.is_file(), "{}", String::from_utf8_lossy(&result.stderr));
    output
}

fn render_wave(rate: u32, labels: &[(u32, &str)], tempo: Option<f32>, format: craft_audio::pcm_export::SampleFormat) -> Vec<u8> {
    let frames = tempo.map_or(rate as usize * 3 / 10, |bpm| (f64::from(rate) * 60. / f64::from(bpm)).round() as usize);
    let pcm = (0..frames).map(|i| pcm_at(i, rate)).collect::<Vec<_>>();
    let mut bytes = craft_audio::pcm_export::write_wav(&pcm, 1, rate, format).unwrap();
    let mut cue = u32::try_from(labels.len()).unwrap().to_le_bytes().to_vec();
    let mut names = b"adtl".to_vec();
    for (i, &(frame, label)) in labels.iter().enumerate() {
        let id = u32::try_from(i + 1).unwrap().to_le_bytes();
        cue.extend(id);
        cue.extend(frame.to_le_bytes());
        cue.extend(b"data");
        cue.extend(0u64.to_le_bytes()); // data chunk and block offsets
        cue.extend(frame.to_le_bytes());
        let mut name = id.to_vec();
        name.extend(label.as_bytes());
        name.push(0);
        chunk(&mut names, b"labl", &name);
    }
    chunk(&mut bytes, b"LIST", &names);
    chunk(&mut bytes, b"cue ", &cue);
    if let Some(bpm) = tempo {
        let mut acid = [0u8; 24];
        acid[12..16].copy_from_slice(&1u32.to_le_bytes());
        acid[16..18].copy_from_slice(&4u16.to_le_bytes());
        acid[18..20].copy_from_slice(&4u16.to_le_bytes());
        acid[20..24].copy_from_slice(&bpm.to_le_bytes());
        chunk(&mut bytes, b"acid", &acid);
    }
    let size = u32::try_from(bytes.len() - 8).unwrap().to_le_bytes();
    bytes[4..8].copy_from_slice(&size);
    bytes
}

fn pcm_at(frame: usize, rate: u32) -> f32 {
    if frame < rate as usize / 10 {
        0.25
    } else if frame < rate as usize * 602 / 3000 {
        -0.5
    } else {
        0.75
    }
}

fn chunk(dest: &mut Vec<u8>, tag: &[u8; 4], body: &[u8]) {
    dest.extend(tag);
    dest.extend(u32::try_from(body.len()).unwrap().to_le_bytes());
    dest.extend(body);
    if body.len() % 2 != 0 {
        dest.push(0);
    }
}
