use craft_audio::AudioBuffer;
use egui::vec2;
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_model::{ChannelFormat, Clip, FileFormat, TrackKind};
use soundcraft_time::{FrameRate, Range};
use soundcraft_ui_egui::{Services, SoundApp};

#[test]
fn export_pcm_mxf_writes_the_selected_mix_and_declares_its_start_timecode() {
    let dir = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Export-PCM-MXF").unwrap();
    let path = dir.join("Broadcast selection.mxf");
    let picked = path.clone();
    let services = Services {
        pick_save: Some(Box::new(move |purpose, _| {
            assert_eq!(purpose, "file.export_mxf_audio");
            Some(picked.clone())
        })),
        ..Default::default()
    };
    let mut engine = Engine::default();
    let session = engine.session_mut();
    session.frame_rate = FrameRate::Fps25;
    session.timecode_start = 3600 * 48_000;
    let selected = Range::new(1920, 7680);
    session.edit.selection = selected;
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Synthetic broadcast sound"));
    let mut left = vec![0.0; 10_000];
    let mut right = left.clone();
    left[1919] = 0.875;
    left[1920] = 0.5;
    right[1921] = -0.25;
    right[7680] = -0.875;
    let audio = AudioBuffer { channels: vec![left, right], sample_rate: 48_000 };
    let source = soundcraft_engine::io::add_source(session, "Generated", audio, None, FileFormat::Wav);
    let clip = Clip::audio(session.new_clip_id(), "Generated", source, 0, 0, 10_000);
    let track = session.track_mut(track).unwrap();
    track.mixer.pan = vec![-1.0, 1.0];
    track.playlists[0].clips.push(clip);

    let mut app = SoundApp::new(engine, None, services);
    assert!(app.dialogs.open_for_command(&app.engine, "file.export_mxf_audio"));
    let mut h = Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1400.0, 900.0)).build_ui_state(
        |ui, app: &mut SoundApp| {
            app.logic(&ui.ctx().clone());
            app.ui(ui);
        },
        app,
    );
    h.run();
    h.get_by_label("Browse…").click();
    h.run_steps(2);
    h.get_by_label("OK").click();
    h.run_steps(2);
    let mxf = std::fs::read(&path).unwrap_or_else(|error| panic!("{error}. {}", h.state().ui.status));
    let decoded = craft_media::mxf::open(mxf.as_slice()).unwrap();
    assert_eq!(decoded.timecode.unwrap().format(), "01:00:00:01");
    assert_eq!(decoded.tracks[0].stored_sample_frames(), 5760);
    let pcm = decoded.read_pcm(mxf.as_slice(), 0, 0, 5760).unwrap();
    assert_eq!(pcm.len(), 2);
    assert!((pcm[0][0] - 0.5).abs() < 0.000_001);
    assert!((pcm[1][1] + 0.25).abs() < 0.000_001);
    assert!(pcm[0][1..].iter().all(|sample| *sample == 0.0));
    assert_eq!(pcm[1][0], 0.0);
    assert!(pcm[1][2..].iter().all(|sample| *sample == 0.0));
    assert_eq!(h.state().engine.session().edit.selection, selected);
    assert!(h.state_mut().run("file.export_mxf_audio", json!({"path": path})).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), mxf);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    std::fs::remove_dir_all(dir).unwrap();
}
