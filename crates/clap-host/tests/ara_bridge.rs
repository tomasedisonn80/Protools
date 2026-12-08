//! Local integration test using public SDK headers and an original native CLAP fixture.
#![cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))]

use soundcraft_clap_host::{AraClip, AraEditor, AraPlacement};
use soundcraft_dsp::SampleBuffer;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;

const ID: &str = "org.soundcraft.fixture.ara";

fn clip(channels: &Arc<SampleBuffer>, placement: AraPlacement) -> AraClip {
    AraClip { name: "Test source".into(), source_id: "source-3".into(), modification_id: "clip-17".into(), audio: channels.clone(), placement }
}

fn observed(bytes: &[u8]) -> ([f64; 8], i32) {
    assert_eq!(bytes.len(), 72);
    let values = std::array::from_fn(|i| f64::from_ne_bytes(bytes[8 * i..8 * (i + 1)].try_into().unwrap()));
    let edit = i32::from_ne_bytes(bytes[68..72].try_into().unwrap());
    (values, edit)
}

#[test]
#[ignore = "requires the published ARA/CLAP headers and a C++ compiler; see docs/codex-dex/ara-editor.md"]
fn native_ara_document_reads_immutable_samples_and_relinks_its_archive() {
    let ara = std::env::var_os("SOUNDCRAFT_TEST_ARA_API").expect("provide the ARA_API header directory");
    let clap = std::env::var_os("SOUNDCRAFT_TEST_CLAP_HEADERS").expect("provide the CLAP include directory");
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("ara-bridge-{}.clap", std::process::id()));
    let status = Command::new("c++")
        .args(["-std=c++17", "-Wall", "-Wextra", "-Werror", "-shared", "-fPIC", "-I"])
        .arg(ara)
        .arg("-I")
        .arg(clap)
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ara_fixture/editor.cpp"))
        .arg("-o")
        .arg(&path)
        .status()
        .expect("compile the original CLAP fixture against the SDK headers");
    assert!(status.success());

    let channels = Arc::new(SampleBuffer {
        sample_rate: 8.,
        channels: vec![(0..8).map(|i| (i as f32 + 1.) / 16.).collect(), (0..8).map(|i| -(i as f32 + 1.) / 8.).collect()],
    });
    let original_pcm = channels.channels.clone();
    let initial = AraPlacement { source_start: 0.125, timeline_start: 2., duration: 0.5 };
    let trimmed = AraPlacement { source_start: 0.375, timeline_start: 2.25, duration: 0.25 };
    assert!(AraEditor::open(&path, "unknown", clip(&channels, initial)).is_err());
    let mut editor = AraEditor::open(&path, ID, clip(&channels, initial)).expect("open the ARA host document");
    let second = AraEditor::open(&path, ID, clip(&channels, initial)).expect("lease the same factory with a second document");
    drop(second);
    let (values, edit) = observed(&editor.save().unwrap().bytes);
    assert_eq!(&values[..7], &[0.125, 2., 0.5, 0.0625, -0.375, 0.5, -1.]);
    assert_eq!(edit, 0);
    assert!(editor.set_placement(AraPlacement { duration: 2., ..initial }).is_err());
    editor.set_placement(trimmed).unwrap();
    let archive = editor.save().unwrap();
    assert_eq!(archive.source_id, "source-3");
    assert_eq!(archive.modification_id, "clip-17");
    let (values, edit) = observed(&archive.bytes);
    assert_eq!(&values[..7], &[0.375, 2.25, 0.25, 0.0625, -0.375, 0.5, -1.]);
    assert_eq!(edit, 17);
    drop(editor);

    let mut mismatched = clip(&channels, trimmed);
    mismatched.source_id = "different-source".into();
    let mut wrong_source = AraEditor::open(&path, ID, mismatched).unwrap();
    assert!(wrong_source.restore(&archive).is_err());
    drop(wrong_source);

    let mut restored = AraEditor::open(&path, ID, clip(&channels, trimmed)).unwrap();
    let mut corrupt = archive.clone();
    corrupt.bytes.pop();
    assert!(restored.restore(&corrupt).is_err());
    assert_eq!(observed(&restored.save().unwrap().bytes).1, 0);
    restored.restore(&archive).unwrap();
    assert_eq!(restored.save().unwrap(), archive);
    drop(restored);
    assert_eq!(channels.channels, original_pcm);
    std::fs::remove_file(&path).unwrap();
}
