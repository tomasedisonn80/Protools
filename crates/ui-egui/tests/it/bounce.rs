//! Bounce Mix renders across frames behind a progress window instead of freezing the app.
use egui::vec2;
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_model::{ChannelFormat, Clip, FileFormat, Route, Session, TrackId, TrackKind};
use soundcraft_ui_egui::dialogs::Dialog;
use soundcraft_ui_egui::{MainWindow, Services, SoundApp};
use std::path::{Path, PathBuf};

fn harness() -> Harness<'static, SoundApp> {
    let app = SoundApp::new(soundcraft_engine::demo::demo_engine(), None, Services::default());
    let mut h = Harness::builder()
        .with_context_setup(soundcraft_ui_egui::framework::install_headless)
        .with_size(vec2(1400.0, 900.0))
        .with_max_steps(1_000)
        .build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(5);
    h
}

/// How many frames a bounce may take before a test calls it stuck. A frame renders for a slice of
/// wall-clock time, so a slow CPU needs many more frames than the harness's `max_steps`.
const MAX_FRAMES: usize = 100_000;

/// Steps frames until the bounce ends, then lets the app settle.
fn finish_bounce(h: &mut Harness<'_, SoundApp>) {
    let mut frames = 0;
    while h.state().bounce.is_some() {
        h.step();
        frames += 1;
        assert!(frames < MAX_FRAMES, "the bounce did not finish within {MAX_FRAMES} frames");
    }
    h.run();
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("soundcraft-ui-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn open_bounce_dialog(h: &mut Harness<'_, SoundApp>, file: &Path) {
    let app = h.state_mut();
    assert!(app.dialogs.open_for_command(&app.engine, "file.bounce_mix"));
    if let Some(Dialog::Bounce { path, .. }) = &mut app.dialogs.open {
        *path = file.to_string_lossy().into_owned();
    }
    h.run_steps(2);
}

fn bounce_from_dialog(h: &mut Harness<'_, SoundApp>, file: &Path) {
    open_bounce_dialog(h, file);
    h.get_by_label("Bounce").click();
    h.run_steps(3);
    assert!(h.state().bounce.is_some(), "{}", h.state().ui.status);
    assert!(h.query_by_label("Bounce Mix").is_none());
}

fn start_bounce_with_import(h: &mut Harness<'_, SoundApp>, file: &Path) {
    open_bounce_dialog(h, file);
    h.get_by_label("Import bounce into session").click();
    h.run_steps(2);
    h.get_by_label("Bounce").click();
    // The progress window needs a layout pass before exposing its Cancel button.
    h.run_steps(3);
}

fn finish_bounce_and_import(h: &mut Harness<'_, SoundApp>) {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while h.state().bounce.is_some() || h.state().imports.busy() {
        h.step();
        assert!(std::time::Instant::now() < until, "{}", h.state().ui.status);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    h.run_steps(2);
}

fn add_bounce_signal(session: &mut Session, name: &str, level: f32, route: Route) -> TrackId {
    let id = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some(name));
    let audio = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![level; 4800]] };
    let source = soundcraft_engine::io::add_source(session, name, audio, None, FileFormat::Wav);
    let clip = Clip::audio(session.new_clip_id(), name, source, 0, 0, 4800);
    let track = session.track_mut(id).unwrap();
    track.mixer.output = route;
    track.playlists[0].clips.push(clip);
    id
}

#[test]
fn the_bounce_dialog_delivers_a_lossless_master_and_its_companion_mp3() {
    let dir = scratch("bounce-dialog-companion");
    let master = dir.join("Delivery.wav");
    let companion = master.with_extension("mp3");
    let mut h = harness();
    let app = h.state_mut();
    app.run("session.new", json!({})).unwrap();
    add_bounce_signal(app.engine.session_mut(), "Review signal", 0.375, Route::Main);

    open_bounce_dialog(&mut h, &master);
    h.run();
    h.get_by_label("Create companion MP3").click();
    h.run();
    h.get_by_label("Bounce").click();
    h.run_steps(3);
    finish_bounce(&mut h);

    let Some(Dialog::BounceResults(reports)) = &h.state().dialogs.open else {
        panic!("expected per-file delivery results: {}", h.state().ui.status);
    };
    assert_eq!(reports.len(), 2);
    assert_eq!((&reports[0].path, reports[0].companion), (&master, false));
    assert_eq!((&reports[1].path, reports[1].companion), (&companion, true));
    assert!(reports.iter().all(|report| matches!(report.outcome, soundcraft_engine::cmd::BounceFileOutcome::Written { .. })));
    let (wav, wav_pcm) = craft_audio::decode(&std::fs::read(master).unwrap(), Some("wav")).unwrap();
    let (mp3, mp3_pcm) = craft_audio::decode(&std::fs::read(companion).unwrap(), Some("mp3")).unwrap();
    assert_eq!((wav.sample_rate, wav.channels, wav.frames), (48_000, 2, 4800));
    assert_eq!((mp3.sample_rate, mp3.channels), (48_000, 2));
    assert!(mp3.frames > wav.frames);
    assert!(wav_pcm.channels[0][2500] > 0.1);
    assert!(mp3_pcm.channels[0].iter().any(|&sample| sample > 0.1));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_bounce_dialog_delivers_two_chosen_sources_with_independent_names() {
    use egui::accesskit::Role;

    let dir = scratch("bounce-dialog-named-sources");
    let base = dir.join("Client.wav");
    let mut harness = harness();
    let app = harness.state_mut();
    app.run("session.new", json!({})).unwrap();
    let session = app.engine.session_mut();
    session.add_bus("Spare Bus", ChannelFormat::Stereo);
    let dialogue = session.add_bus("Dialogue Bus", ChannelFormat::Mono);
    add_bounce_signal(session, "Main only", 0.375, Route::Main);
    add_bounce_signal(session, "Voice only", -0.625, Route::Bus(dialogue));

    open_bounce_dialog(&mut harness, &base);
    harness.get_by_label("Add Bounce Source").click();
    harness.run();
    harness.get_by_role_and_label(Role::ComboBox, "Bounce Source 2").click();
    harness.run_steps(2);
    harness.get_by_label("Dialogue Bus").click();
    harness.run_steps(2);
    harness.get_by_label("File suffix 2").focus();
    harness.run_steps(2);
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    harness.event(egui::Event::Text("Voice".into()));
    harness.run_steps(2);
    harness.get_by_label("Bounce").click();
    harness.run_steps(3);
    finish_bounce(&mut harness);
    assert_eq!(harness.state().ui.status, "Wrote 2 of 2 bounce files");
    assert!(
        matches!(&harness.state().dialogs.open, Some(Dialog::BounceResults(files)) if files.len() == 2 && files[1].source.source == Some(dialogue))
    );
    let read = |file| craft_audio::decode(&std::fs::read(dir.join(file)).unwrap(), Some("wav")).unwrap().1;
    let main = read("Client - Main Mix.wav");
    let voice = read("Client - Voice.wav");
    assert_eq!((main.frames(), voice.frames(), voice.num_channels()), (4800, 4800, 1));
    assert!(main.channels[0][2000] > 0.1 && voice.channels[0][2000] < -0.3);
    assert!(!base.exists());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn choosing_a_bus_in_the_bounce_dialog_excludes_the_main_only_signal() {
    use egui::accesskit::Role;

    let dir = scratch("bounce-bus-source");
    let bus_file = dir.join("Bus.wav");
    let mut h = harness();
    let app = h.state_mut();
    app.run("session.new", json!({})).unwrap();
    let session = app.engine.session_mut();
    let bus = session.add_bus("Dialogue Bus", ChannelFormat::Mono);
    add_bounce_signal(session, "Main signal", 0.375, Route::Main);
    add_bounce_signal(session, "Bus signal", -0.625, Route::Bus(bus));

    let main_file = dir.join("Main.wav");
    app.run("file.bounce_mix", json!({"path": main_file, "dither": false})).unwrap();
    assert!(app.dialogs.open_for_command(&app.engine, "file.bounce_mix"));
    if let Some(Dialog::Bounce { path, .. }) = &mut app.dialogs.open {
        *path = bus_file.to_string_lossy().into_owned();
    }
    h.run_steps(2);
    h.get_by_role_and_label(Role::ComboBox, "Source").click();
    h.run_steps(2);
    h.get_by_label("Dialogue Bus").click();
    h.run_steps(2);
    assert!(matches!(&h.state().dialogs.open, Some(Dialog::Bounce { source: Some(id), .. }) if *id == bus));
    h.get_by_label("Bounce").click();
    h.run_steps(2);
    finish_bounce(&mut h);

    let (_, main) = craft_audio::decode(&std::fs::read(main_file).unwrap(), Some("wav")).unwrap();
    let (_, bus) = craft_audio::decode(&std::fs::read(bus_file).unwrap(), Some("wav")).unwrap();
    assert_eq!(main.frames(), 4800);
    assert_eq!(bus.frames(), main.frames());
    assert_eq!(bus.num_channels(), 1);
    assert!(main.channels[0].iter().all(|sample| *sample > 0.1));
    let expected_bus_level = -0.625 * 10.0_f32.powf(-3.0 / 20.0);
    assert!(bus.channels[0].iter().all(|sample| (*sample - expected_bus_level).abs() < 0.000_1));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn routing_selectors_bounce_their_assigned_buses() {
    let dir = scratch("bounce-routing-selector");
    let mut h = harness();
    let app = h.state_mut();
    app.run("session.new", json!({})).unwrap();
    app.ui.window = MainWindow::Mix;
    let session = app.engine.session_mut();
    let narration = session.add_bus("Narration Bus", ChannelFormat::Mono);
    let score = session.add_bus("Score Bus", ChannelFormat::Mono);
    let narration_track = add_bounce_signal(session, "Narration", 0.5, Route::Bus(narration));
    let score_track = add_bounce_signal(session, "Score", -0.5, Route::Bus(score));
    h.run_steps(4);

    for (name, track, bus, sign) in [("Narration", narration_track, narration, 1.0), ("Score", score_track, score, -1.0)] {
        h.get_by_label(&format!("Output for {name}")).click();
        h.run_steps(2);
        h.get_by_label("Bounce this path…").click();
        h.run_steps(2);
        let file = dir.join(format!("{name}.wav"));
        let Some(Dialog::Bounce { path, source, .. }) = &mut h.state_mut().dialogs.open else { panic!("Bounce Mix should be open") };
        assert_eq!(*source, Some(bus));
        *path = file.to_string_lossy().into_owned();
        h.get_by_label("Bounce").click();
        h.run_steps(2);
        finish_bounce(&mut h);

        let (_, result) = craft_audio::decode(&std::fs::read(file).unwrap(), Some("wav")).unwrap();
        assert_eq!(result.num_channels(), 1);
        assert_eq!(result.frames(), 4800);
        assert!(result.channels[0].iter().all(|sample| sample * sign > 0.3));
        assert_eq!(h.state().engine.session().track(track).unwrap().mixer.output, Route::Bus(bus));
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn mono_bounce_sums_both_stereo_channels_into_one_file() {
    let dir = scratch("bounce-mono");
    let file = dir.join("Mono.wav");
    let mut h = harness();
    let app = h.state_mut();
    app.run("session.new", json!({})).unwrap();
    let session = app.engine.session_mut();
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Stereo signal"));
    let mut left = vec![0.5; 4800];
    let mut right = vec![-0.25; 4800];
    left[1600..3200].fill(0.0);
    right[..1600].fill(0.0);
    let input = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![left, right] };
    let source = soundcraft_engine::io::add_source(session, "Stereo signal", input, None, FileFormat::Wav);
    let clip = Clip::audio(session.new_clip_id(), "Stereo signal", source, 0, 0, 4800);
    let track = session.track_mut(track).unwrap();
    track.mixer.pan = vec![-1.0, 1.0];
    track.playlists[0].clips.push(clip);

    assert!(app.dialogs.open_for_command(&app.engine, "file.bounce_mix"));
    if let Some(Dialog::Bounce { path, .. }) = &mut app.dialogs.open {
        *path = file.to_string_lossy().into_owned();
    }
    h.run_steps(2);
    h.get_by_label("Sum to mono").click();
    h.run_steps(2);
    h.get_by_label("Bounce").click();
    h.run_steps(2);
    finish_bounce(&mut h);

    let (_, output) = craft_audio::decode(&std::fs::read(file).unwrap(), Some("wav")).unwrap();
    assert_eq!(output.num_channels(), 1);
    assert_eq!(output.frames(), 4800);
    for (span, level) in output.channels[0].chunks_exact(1600).zip([0.25, -0.125, 0.125]) {
        assert!(span.iter().all(|sample| (sample - level).abs() < 0.000_1));
    }
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn bounce_dialog_pads_to_picture_frames_without_changing_the_selection() {
    let dir = scratch("bounce-frame-padding");
    let original = dir.join("Selected.wav");
    let padded = dir.join("Padded.wav");
    let mut h = harness();
    let app = h.state_mut();
    app.run("session.new", json!({})).unwrap();
    let session = app.engine.session_mut();
    session.frame_rate = soundcraft_time::FrameRate::Fps25;
    session.timecode_start = 500;
    add_bounce_signal(session, "Signal through the selection edges", 0.5, Route::Main);
    let selection = soundcraft_time::Range::new(2000, 2900);
    session.edit.selection = selection;
    app.run("file.bounce_mix", json!({"path": original, "dither": false})).unwrap();
    assert!(app.dialogs.open_for_command(&app.engine, "file.bounce_mix"));
    if let Some(Dialog::Bounce { path, .. }) = &mut app.dialogs.open {
        *path = padded.to_string_lossy().into_owned();
    }
    h.run_steps(2);
    h.get_by_label("Pad to picture frames").click();
    h.run_steps(2);
    h.get_by_label("Bounce").click();
    h.run_steps(2);
    finish_bounce(&mut h);

    let (_, original) = craft_audio::decode(&std::fs::read(original).unwrap(), Some("wav")).unwrap();
    let bytes = std::fs::read(padded).unwrap();
    let (_, output) = craft_audio::decode(&bytes, Some("wav")).unwrap();
    // Absolute frame edges are 1920 and 3840. In the project they are 1420 and 3340.
    assert_eq!(output.frames(), 1920);
    assert_eq!(original.frames(), 900);
    assert_eq!(craft_audio::probe(&bytes, None).unwrap().bwf.unwrap().time_reference, 1920);
    for (channel, unchanged) in output.channels.iter().zip(&original.channels) {
        assert!(channel[..580].iter().all(|sample| *sample == 0.0));
        assert!(unchanged.iter().any(|sample| *sample > 0.1));
        assert_eq!(&channel[580..1480], unchanged.as_slice());
        assert!(channel[1480..].iter().all(|sample| *sample == 0.0));
    }
    assert_eq!(h.state().engine.session().edit.selection, selection);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_successful_bounce_imports_the_delivery_at_its_original_start() {
    let dir = scratch("bounce-import-success");
    let file = dir.join("Delivered Mix.wav");
    let mut h = harness();
    let app = h.state_mut();
    app.run("session.new", json!({})).unwrap();
    let session = app.engine.session_mut();
    add_bounce_signal(session, "Generated signal", 0.5, Route::Main);
    let range = soundcraft_time::Range::new(2400, 3600);
    session.edit.selection = range;
    start_bounce_with_import(&mut h, &file);
    finish_bounce_and_import(&mut h);

    let app = h.state_mut();
    assert!(app.ui.status.contains("Bounced and imported Delivered Mix.wav"), "{}", app.ui.status);
    let session = app.engine.session();
    assert_eq!(session.tracks.len(), 2);
    assert_eq!(session.sources.len(), 2);
    assert_eq!(session.edit.selection, range);
    let track = session.track_by_name("Delivered Mix").unwrap();
    let clip = &track.clips()[0];
    assert_eq!((clip.start, clip.length), (range.start, range.len()));
    let source = session.pool.get(clip.source().unwrap()).unwrap();
    let (_, delivered) = craft_audio::decode(&std::fs::read(&file).unwrap(), Some("wav")).unwrap();
    assert_eq!(source.buffer.channels, delivered.channels);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(app.engine.session().tracks.len(), 1);
    assert!(file.is_file());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_named_bounce_preset_recalls_the_delivery_settings_without_changing_the_filename() {
    let dir = scratch("bounce-dialog-preset");
    let project = dir.join("Project.scraft");
    let unused = dir.join("Designing.wav");
    let delivered = dir.join("Client dialogue.aiff");
    let mut h = harness();
    let app = h.state_mut();
    app.run("session.new", json!({})).unwrap();
    let session = app.engine.session_mut();
    let bus = session.add_bus("Dialogue Bus", ChannelFormat::Mono);
    add_bounce_signal(session, "Main signal", 0.375, Route::Main);
    add_bounce_signal(session, "Dialogue signal", -0.625, Route::Bus(bus));
    open_bounce_dialog(&mut h, &unused);
    let Some(Dialog::Bounce { source, format, bit_depth, sample_rate, sum_mono, pad_to_frame, normalize, .. }) = &mut h.state_mut().dialogs.open
    else {
        panic!("Bounce Mix should be open")
    };
    *source = Some(bus);
    *format = craft_audio::EncodeFormat::Aiff;
    *bit_depth = "16".into();
    *sample_rate = Some(44_100);
    *sum_mono = true;
    *pad_to_frame = true;
    *normalize = true;
    h.run_steps(3);
    h.get_by_label("Bounce Preset Name").focus();
    h.run_steps(2);
    h.event(egui::Event::Text("Dialogue review".into()));
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
    assert!(h.state().bounce.is_none() && !unused.exists());
    assert!(h.state().ui.status.contains("Saved bounce preset Dialogue review"), "{}", h.state().ui.status);
    h.state_mut().run("session.save_as", json!({"path": project})).unwrap();

    let mut reopened = harness();
    reopened.state_mut().run("session.open", json!({"path": project})).unwrap();
    open_bounce_dialog(&mut reopened, &delivered);
    reopened.get_by_label("Recall Bounce Preset").click();
    reopened.run_steps(2);
    reopened.get_by_label("Dialogue review").click();
    reopened.run_steps(2);
    assert!(
        matches!(&reopened.state().dialogs.open, Some(Dialog::Bounce { path, source: Some(selected), format: craft_audio::EncodeFormat::Aiff, bit_depth, sample_rate: Some(44_100), sum_mono: true, pad_to_frame: true, normalize: true, .. }) if path == delivered.to_str().unwrap() && *selected == bus && bit_depth == "16")
    );
    reopened.get_by_label("Bounce").click();
    reopened.run_steps(3);
    finish_bounce(&mut reopened);
    let (info, audio) = craft_audio::decode(&std::fs::read(&delivered).unwrap(), Some("aiff")).unwrap();
    assert_eq!((info.sample_format, info.sample_rate, info.channels, info.frames), (craft_audio::SampleFormat::Int16, 44_100, 1, 4410));
    assert!(audio.channels[0][2205] < -0.7 && audio.peak() > 0.98);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn bounce_dialog_writes_audio_at_the_selected_output_rate() {
    let dir = scratch("bounce-dialog-rate");
    let path = dir.join("Delivery.wav");
    let mut h = harness();
    let app = h.state_mut();
    app.run("session.new", json!({})).unwrap();
    let session = app.engine.session_mut();
    add_bounce_signal(session, "Generated signal", 0.5, Route::Main);
    session.edit.selection = soundcraft_time::Range::new(0, 2400);
    assert!(app.dialogs.open_for_command(&app.engine, "file.bounce_mix"));
    let Some(Dialog::Bounce { path: draft, .. }) = &mut app.dialogs.open else { panic!("Bounce Mix should be open") };
    *draft = path.to_string_lossy().into_owned();
    h.run_steps(3);
    h.get_by_label("Sample Rate").click();
    h.run_steps(3);
    h.get_by_label("44100 Hz").click();
    h.run_steps(3);
    h.get_by_label("Bounce").click();
    h.run_steps(3);
    finish_bounce(&mut h);
    let audio = craft_audio::probe(&std::fs::read(&path).unwrap(), Some("wav")).unwrap();
    assert_eq!((audio.sample_rate, audio.frames), (44_100, 2205));
    assert_eq!(h.state().engine.session().sample_rate.hz(), 48_000);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn bounce_mix_browses_to_mp3_and_delivers_the_selected_stereo_audio() {
    let dir = scratch("bounce-mp3");
    let path = dir.join("Client Mix.mp3");
    let picked = path.clone();
    let mut h = harness();
    let app = h.state_mut();
    app.run("session.new", json!({})).unwrap();
    app.services.pick_save = Some(Box::new(move |purpose, _| {
        assert_eq!(purpose, "file.bounce_mix");
        Some(picked.clone())
    }));
    let session = app.engine.session_mut();
    let frames = 24 * 1152;
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Generated music"));
    let tone = |hz: f32| (0..frames).map(|sample| (sample as f32 * std::f32::consts::TAU * hz / 48_000.0).sin() * 0.25).collect();
    let signal = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![tone(440.0_f32), tone(650.0_f32)] };
    let source = soundcraft_engine::io::add_source(session, "Generated music", signal, None, FileFormat::Wav);
    let clip = Clip::audio(session.new_clip_id(), "Music", source, 0, 0, frames as i64);
    soundcraft_engine::edit::place_clip(session, track, clip);
    session.edit.selection = soundcraft_time::Range::new(0, frames as i64);
    assert!(app.dialogs.open_for_command(&app.engine, "file.bounce_mix"));
    h.run_steps(4);
    h.get_by_label("Browse…").click();
    h.run_steps(3);
    assert!(matches!(&h.state().dialogs.open, Some(Dialog::Bounce { format: craft_audio::EncodeFormat::Mp3, .. })));
    h.get_by_label("Bounce").click();
    h.run_steps(3);
    finish_bounce(&mut h);
    let (info, played) = craft_audio::decode(&std::fs::read(&path).unwrap(), Some("mp3")).unwrap();
    assert_eq!((info.codec, info.sample_rate, info.channels), (craft_audio::CodecId::Mp3, 48_000, 2));
    assert!(played.frames().abs_diff(frames) <= 1152, "{} decoded frames", played.frames());
    assert!(played.peak() > 0.1);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_failed_bounce_publication_does_not_import_a_clip() {
    let dir = scratch("bounce-import-failure");
    let destination = dir.join("Occupied.wav");
    std::fs::create_dir(&destination).unwrap();
    let mut h = harness();
    h.state_mut().run("session.new", json!({})).unwrap();
    let session = h.state_mut().engine.session_mut();
    add_bounce_signal(session, "Generated signal", 0.25, Route::Main);
    start_bounce_with_import(&mut h, &destination);
    finish_bounce_and_import(&mut h);

    let app = h.state();
    assert!(app.ui.status.contains("Occupied.wav"), "{}", app.ui.status);
    assert_eq!(app.engine.session().tracks.len(), 1);
    assert_eq!(app.engine.session().sources.len(), 1);
    assert!(destination.is_dir());
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn enter_on_a_focused_cancel_closes_the_dialog_and_starts_no_bounce() {
    let dir = scratch("bounce-enter-cancel");
    let file = dir.join("Mix.wav");
    let mut h = harness();
    let app = h.state_mut();
    assert!(app.dialogs.open_for_command(&app.engine, "file.bounce_mix"));
    if let Some(Dialog::Bounce { path, .. }) = &mut app.dialogs.open {
        *path = file.to_string_lossy().into_owned();
    }
    h.run_steps(2);
    h.get_by_label("Cancel").focus();
    h.run_steps(2);
    h.event(egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE });
    h.run_steps(3);
    assert!(h.state().dialogs.open.is_none());
    assert!(h.state().bounce.is_none(), "Cancel started a bounce");
    assert!(!file.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_bounce_renders_across_frames_with_progress_until_its_file_is_written() {
    let dir = scratch("bounce-frames");
    let mut h = harness();
    bounce_from_dialog(&mut h, &dir.join("Mix.wav"));
    let frames = h.state().bounce.as_ref().map_or(0, |b| b.range().len());
    let mut progress = Vec::new();
    for _ in 0..4 {
        progress.push(h.state().bounce.as_ref().map_or(1.0, |b| b.progress()));
        h.get_by_label("Cancel");
        h.step();
    }
    assert!(progress.is_sorted() && progress[0] < progress[3] && progress[3] < 1.0, "{progress:?}");
    finish_bounce(&mut h);
    assert!(h.state().bounce.is_none());
    assert!(h.state().ui.status.starts_with("Bounced Mix.wav (peak"), "{}", h.state().ui.status);
    let (_, file) = craft_audio::decode(&std::fs::read(dir.join("Mix.wav")).unwrap(), None).unwrap();
    assert_eq!(file.frames() as i64, frames);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_bounce_keeps_going_while_the_window_is_hidden() {
    let dir = scratch("bounce-hidden");
    let mut h = harness();
    bounce_from_dialog(&mut h, &dir.join("Hidden.wav"));
    let ctx = h.ctx.clone();
    let mut calls = 0;
    while h.state().bounce.is_some() {
        let _ = ctx.run_logic(&egui::RawInput::default(), |ctx| h.state_mut().logic(ctx));
        assert!(h.state().bounce.is_none() || ctx.has_requested_repaint());
        calls += 1;
        assert!(calls < MAX_FRAMES);
    }
    assert!(calls > 3, "{calls}");
    assert!(h.state().ui.status.starts_with("Bounced Hidden.wav"), "{}", h.state().ui.status);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_session_cannot_be_replaced_while_it_bounces() {
    let dir = scratch("bounce-replace");
    let mut h = harness();
    let tracks = h.state().engine.session().tracks.len();
    bounce_from_dialog(&mut h, &dir.join("Mix.wav"));
    for id in ["session.new", "session.open", "session.close", "session.revert"] {
        let err = h.state_mut().run(id, json!({"path": dir.join("Other.scraft").to_string_lossy()})).unwrap_err();
        assert!(err.contains("bounce"), "{id}: {err}");
    }
    assert_eq!(h.state().engine.session().tracks.len(), tracks);
    assert!(h.state().bounce.is_some());
    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    assert!(h.state_mut().run("session.close", json!({})).is_ok());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cancel_or_escape_stops_a_bounce_and_leaves_no_file() {
    let dir = scratch("bounce-cancel");
    let mut h = harness();
    let before = h.state().engine.session_arc();
    start_bounce_with_import(&mut h, &dir.join("Clicked.wav"));
    assert!(h.state().bounce.is_some());
    h.get_by_label("Cancel").click();
    h.run_steps(2);
    assert!(h.state().bounce.is_none());
    assert_eq!(h.state().ui.status, "Bounce cancelled");
    start_bounce_with_import(&mut h, &dir.join("Escaped.wav"));
    assert!(h.state().bounce.is_some());
    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    assert!(h.state().bounce.is_none());
    assert!(!h.state().imports.busy());
    assert_eq!(h.state().engine.session().tracks.len(), before.tracks.len());
    assert_eq!(h.state().engine.session().sources.len(), before.sources.len());
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The largest gap between `int` and `float` in 16-bit LSBs.
fn max_error_lsb(int: &Path, float: &Path) -> f64 {
    let (_, a) = craft_audio::decode(&std::fs::read(int).unwrap(), None).unwrap();
    let (_, b) = craft_audio::decode(&std::fs::read(float).unwrap(), None).unwrap();
    let mut worst = 0.0f64;
    for (i, f) in a.channels.iter().zip(&b.channels) {
        for (x, y) in i.iter().zip(f) {
            worst = worst.max((f64::from(*x) - f64::from(y.clamp(-1.0, 1.0))).abs() * 32768.0);
        }
    }
    worst
}

/// Bounces from the dialog at `bit_depth`, ticking Dither when `dither`, and waits for the file.
fn bounce_with(h: &mut Harness<'_, SoundApp>, file: &Path, bit_depth: &str, dither: bool) {
    let app = h.state_mut();
    assert!(app.dialogs.open_for_command(&app.engine, "file.bounce_mix"));
    if let Some(Dialog::Bounce { path, bit_depth: depth, .. }) = &mut app.dialogs.open {
        *path = file.to_string_lossy().into_owned();
        *depth = bit_depth.into();
    }
    h.run_steps(2);
    if dither {
        h.get_by_label("Dither (TPDF)").click();
        h.run_steps(2);
    }
    h.get_by_label("Bounce").click();
    h.run_steps(3);
    finish_bounce(h);
    assert!(h.state().bounce.is_none());
    assert!(file.exists(), "{}", h.state().ui.status);
}

#[test]
fn the_bounce_dialog_dithers_only_when_dither_is_ticked() {
    let dir = scratch("bounce-dither");
    let mut h = harness();
    let app = h.state_mut();
    assert!(app.dialogs.open_for_command(&app.engine, "file.bounce_mix"));
    match &app.dialogs.open {
        Some(Dialog::Bounce { dither, .. }) => assert!(!dither, "Dither starts off"),
        other => panic!("{other:?}"),
    }
    app.dialogs.open = None;
    bounce_with(&mut h, &dir.join("Float.wav"), "32f", false);
    bounce_with(&mut h, &dir.join("Plain.wav"), "16", false);
    bounce_with(&mut h, &dir.join("Dithered.wav"), "16", true);
    let plain = max_error_lsb(&dir.join("Plain.wav"), &dir.join("Float.wav"));
    let dithered = max_error_lsb(&dir.join("Dithered.wav"), &dir.join("Float.wav"));
    assert!(plain <= 0.5 + 1e-3, "{plain}");
    assert!(dithered > 0.6, "{dithered}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn bounce_dialog_writes_standalone_aac_with_constant_bitrate_or_variable_quality() {
    use egui::accesskit::Role;
    use soundcraft_engine::cmd::AacBounceRate;
    let dir = scratch("aac-rate-control");
    let mut h = harness();
    h.state_mut().engine = soundcraft_engine::Engine::default();
    let session = h.state_mut().engine.session_mut();
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Generated stereo test"));
    let frames = 96_000;
    let band = |hz: f32| {
        (0..frames)
            .map(|frame| {
                let phase = std::f32::consts::TAU * frame as f32 / 48_000.0;
                (phase * hz).sin() * 0.25 + (phase * hz * 3.73).sin() * 0.125 * (frame / 12_000 % 2) as f32
            })
            .collect()
    };
    let audio = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![band(411.0), band(691.0)] };
    let source = soundcraft_engine::io::add_source(session, "Generated stereo test", audio, None, FileFormat::Wav);
    let clip = Clip::audio(session.new_clip_id(), "Generated stereo test", source, 0, 0, frames as i64);
    soundcraft_engine::edit::place_clip(session, track, clip);
    session.edit.selection = soundcraft_time::Range::new(0, frames as i64);
    let mut sizes = Vec::new();

    for (name, bitrate) in [("Constant 96", Some(96)), ("Constant 192", Some(192)), ("Variable", None)] {
        let path = dir.join(format!("{name}.m4a"));
        let picked = path.clone();
        h.state_mut().services.pick_save = Some(Box::new(move |_, _| Some(picked.clone())));
        let app = h.state_mut();
        assert!(app.dialogs.open_for_command(&app.engine, "file.bounce_mix"));
        h.run_steps(3);
        h.get_by_label("Browse…").click();
        h.run_steps(2);
        assert!(matches!(h.state().dialogs.open, Some(Dialog::Bounce { format: craft_audio::EncodeFormat::Aac, .. })));
        h.get_by_label("AAC Rate Control").click();
        h.run();
        h.get_by_label(if bitrate.is_some() { "Constant bitrate" } else { "Quality-based VBR" }).click();
        h.run();
        if let Some(rate) = bitrate {
            h.get_by_label("AAC Bitrate").click();
            h.run_steps(3);
            h.get_by_label(&format!("{rate} kbit/s")).click_accesskit();
            h.run_steps(3);
        } else {
            h.get_by_role_and_label(Role::Slider, "AAC Quality").set_value_accesskit(80.0);
            h.run_steps(3);
        }
        let Some(Dialog::Bounce { aac_rate, .. }) = &h.state().dialogs.open else { panic!("Bounce Mix should be open") };
        assert_eq!(*aac_rate, bitrate.map_or(AacBounceRate::Quality { percent: 80 }, |kbps| AacBounceRate::Constant { kbps }));
        h.get_by_label("Bounce").click();
        h.run_steps(3);
        finish_bounce(&mut h);
        let bytes = std::fs::read(&path).unwrap_or_else(|err| panic!("{err}: {}", h.state().ui.status));
        let (info, played) = craft_audio::decode(&bytes, Some("m4a")).unwrap();
        assert_eq!((info.codec, info.sample_rate, info.channels), (craft_audio::CodecId::Aac, 48_000, 2));
        assert!(played.frames().abs_diff(frames) <= 1024, "{} decoded frames", played.frames());
        assert!(played.peak() > 0.1);
        sizes.push(bytes.len());
    }
    assert!(sizes[1] > sizes[0], "expected the higher constant-rate target to carry more bits: {sizes:?}");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn bounce_dialog_packs_stereo_and_surround_stems_in_the_named_channel_order() {
    let dir = scratch("packed-stems");
    let target = dir.join("Packed.wav");
    let mut h = harness();
    let app = h.state_mut();
    app.run("session.new", json!({})).unwrap();
    let session = app.engine.session_mut();
    session.timecode_start = 48_000;
    let sources = [("Stereo score", ChannelFormat::Stereo, 0.125), ("Surround effects", ChannelFormat::Surround51, -0.0625)];
    let mut expected = Vec::new();
    for (name, format, scale) in sources {
        let route = if format == ChannelFormat::Stereo { Route::Main } else { Route::Bus(session.add_bus(name, format)) };
        let track = session.add_track(TrackKind::Audio, format, Some(&format!("Generated {name}")));
        let channels: Vec<Vec<f32>> = (1..=format.channels()).map(|ch| vec![scale * ch as f32; 4096]).collect();
        let audio = craft_audio::AudioBuffer { sample_rate: 48_000, channels: channels.clone() };
        let source = soundcraft_engine::io::add_source(session, name, audio, None, FileFormat::Wav);
        let clip = Clip::audio(session.new_clip_id(), name, source, 0, 0, 4096);
        let track = session.track_mut(track).unwrap();
        track.mixer.output = route;
        track.playlists[0].clips.push(clip);
        expected.extend(channels.into_iter().map(|channel| channel[256..3840].to_vec()));
    }
    session.edit.selection = soundcraft_time::Range::new(256, 3840);
    open_bounce_dialog(&mut h, &target);
    h.get_by_label("Add Bounce Source").click();
    h.run_steps(3);
    h.get_by_label("Pack stems into one Broadcast Wave").click();
    h.run_steps(3);
    let labels = ["Stereo music", "Surround effects"];
    for (index, label) in labels.into_iter().enumerate() {
        h.get_by_label(&format!("Stem label {}", index + 1)).focus();
        h.run_steps(2);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.event(egui::Event::Text(label.into()));
        h.run_steps(2);
    }
    h.get_by_label("Bounce").click();
    h.run_steps(3);
    finish_bounce(&mut h);
    let data = std::fs::read(&target).unwrap_or_else(|err| panic!("{err}: {}", h.state().ui.status));
    let (meta, pcm) = craft_audio::decode(&data, Some("wav")).unwrap();
    assert_eq!((meta.sample_rate, meta.channels, pcm.frames()), (48_000, 8, 3584));
    assert_eq!(pcm.channels, expected);
    let bwf = meta.bwf.unwrap();
    assert_eq!(bwf.time_reference, 48_256);
    let labels: serde_json::Value = serde_json::from_str(bwf.description.strip_prefix("SoundCraft stems v1 ").unwrap()).unwrap();
    assert_eq!(labels, json!([{"name":"Stereo music","first":1,"channels":2}, {"name":"Surround effects","first":3,"channels":6}]));
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn mp3_bounce_dialog_writes_the_selected_cbr_and_resolves_the_quality_preset() {
    use egui::accesskit::Role;
    use soundcraft_engine::cmd::Mp3BounceRate;
    let dir = scratch("mp3-rate-control");
    let mut h = harness();
    h.state_mut().engine = soundcraft_engine::Engine::default();
    let session = h.state_mut().engine.session_mut();
    let frames = 48_000usize;
    let generated: [Vec<f32>; 2] =
        [440.0, 880.0].map(|hz| (0..frames).map(|frame| (frame as f32 * hz * std::f32::consts::TAU / 48_000.0).sin() * 0.25).collect());
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Generated MP3 reference"));
    let input = craft_audio::AudioBuffer { sample_rate: 48_000, channels: generated.into() };
    let source = soundcraft_engine::io::add_source(session, "Generated input", input, None, FileFormat::Wav);
    let clip = Clip::audio(session.new_clip_id(), "Generated input", source, 0, 0, frames as i64);
    soundcraft_engine::edit::place_clip(session, track, clip);
    session.edit.selection = soundcraft_time::Range::new(0, frames as i64);
    let mpeg1_bitrates = [0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 0];
    for (name, selection, expected) in [
        ("Constant 96", Mp3BounceRate::Constant { kbps: 96 }, 96),
        ("Constant 192", Mp3BounceRate::Constant { kbps: 192 }, 192),
        ("Quality 85", Mp3BounceRate::Quality { percent: 85 }, 224),
    ] {
        let path = dir.join(format!("{name}.mp3"));
        let picked = path.clone();
        let app = h.state_mut();
        app.services.pick_save = Some(Box::new(move |_, _| Some(picked.clone())));
        assert!(app.dialogs.open_for_command(&app.engine, "file.bounce_mix"));
        h.run_steps(3);
        h.get_by_label("Browse…").click();
        h.run_steps(2);
        h.get_by_label("MP3 Rate Control").click();
        h.run_steps(3);
        if let Mp3BounceRate::Constant { kbps } = selection {
            h.get_by_label("Constant bitrate").click();
            h.run_steps(3);
            h.get_by_label("MP3 Bitrate").click();
            h.run_steps(3);
            h.get_by_label(&format!("{kbps} kbit/s")).click_accesskit();
        } else {
            h.get_by_label("Quality preset").click();
            h.run_steps(3);
            h.get_by_role_and_label(Role::Slider, "MP3 Quality").set_value_accesskit(85.0);
        }
        h.run_steps(3);
        assert!(matches!(h.state().dialogs.open, Some(Dialog::Bounce { mp3_rate, .. }) if mp3_rate == selection));
        h.get_by_label("Bounce").click();
        h.run_steps(3);
        finish_bounce(&mut h);
        let bytes = std::fs::read(&path).unwrap_or_else(|error| panic!("{error}: {}", h.state().ui.status));
        let mut frame = 0;
        while frame < bytes.len() {
            let header = &bytes[frame..frame + 4];
            assert_eq!((header[0], header[1] & 0xfe, header[2] & 0x0c), (0xff, 0xfa, 0x04));
            let bitrate = mpeg1_bitrates[usize::from(header[2] >> 4)];
            assert_eq!(bitrate, expected, "{name}, frame offset {frame}");
            frame += 144_000 * bitrate / 48_000 + usize::from(header[2] & 0b10 != 0);
        }
        assert_eq!(frame, bytes.len());
        let (info, decoded) = craft_audio::decode(&bytes, Some("mp3")).unwrap();
        assert_eq!((info.sample_rate, info.channels), (48_000, 2));
        assert!(decoded.frames().abs_diff(frames) <= 3 * 1152);
        assert!(decoded.peak() > 0.1);
    }
    std::fs::remove_dir_all(dir).unwrap();
}
