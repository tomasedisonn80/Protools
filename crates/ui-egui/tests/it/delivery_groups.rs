use egui::{Event, Key, Modifiers, Role, vec2};
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::{Value, json};
use soundcraft_engine::{Engine, autosave, edit, io};
use soundcraft_model::{ChannelFormat, Clip, FileFormat, TrackKind};
use soundcraft_ui_egui::{Services, SoundApp};

#[test]
fn a_named_delivery_group_keeps_its_bed_object_and_adm_identity_through_save_and_rename() {
    let mut engine = Engine::default();
    let session = engine.session_mut();
    let bed = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Score bed"));
    let cue = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Moving foley"));
    let spare = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Unassigned cue"));
    session.edit.set_flag(&format!("object.{cue}"), true);
    session.edit.set_flag(&format!("object.{spare}"), true);
    for (track, channels) in [(bed, 2), (cue, 1), (spare, 1)] {
        let pcm = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.125; 2048]; channels] };
        let source = io::add_source(session, "Test cue", pcm, None, FileFormat::Wav);
        let id = session.new_clip_id();
        edit::place_clip(session, track, Clip::audio(id, "Test cue", source, 0, 0, 2048));
    }
    let mut app = SoundApp::new(engine, None, Services::default());
    app.run("window.renderer", json!({})).unwrap();
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1600.0, 1100.0)).build_ui_state(
            |ui, app| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(4);
    h.get_by_label("Delivery Groups").click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::TextInput, "Group Name").click();
    h.event(Event::Text("Music and effects".into()));
    h.run_steps(2);
    h.get_by_role_and_label(Role::Button, "Create").click();
    h.run_steps(3);
    for track in ["Score bed", "Moving foley"] {
        h.get_by_role_and_label(Role::CheckBox, track).click();
        h.run_steps(2);
    }
    let query = |engine: &mut Engine| -> Value { engine.execute("mix.delivery_groups", &json!({})).unwrap() };
    let initial = query(&mut h.state_mut().engine);
    assert_eq!(initial[0]["name"], "Music and effects");
    assert_eq!(initial[0]["tracks"], json!([bed, cue]));
    let group = initial[0]["id"].as_u64().unwrap();
    let content_id = format!("ACO_{:04X}", 0x1001 + group);
    let folder = autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-ADM-Groups").unwrap();
    let export = |engine: &mut Engine, name: &str| {
        let path = folder.join(name);
        engine.execute("file.export_adm", &json!({"path":path,"tracks":[bed,cue,spare],"start":0,"end":2048})).unwrap();
        let bytes = std::fs::read(path).unwrap();
        let start = bytes.windows(4).position(|chunk| chunk == b"axml").unwrap();
        let size = u32::from_le_bytes(bytes[start + 4..start + 8].try_into().unwrap()) as usize;
        String::from_utf8(bytes[start + 8..start + 8 + size].to_vec()).unwrap()
    };
    let first = export(&mut h.state_mut().engine, "Before.wav");
    assert!(first.contains(&format!("audioContentID=\"{content_id}\" audioContentName=\"Music and effects\"")));

    h.get_by_role_and_label(Role::TextInput, "Group Name").click();
    h.event(Event::Key { key: Key::A, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::COMMAND });
    h.event(Event::Text("Music & Foley".into()));
    h.run_steps(2);
    h.get_by_role_and_label(Role::Button, "Rename").click();
    h.run_steps(3);
    let edited = query(&mut h.state_mut().engine);
    assert_eq!(edited, json!([{"id":group,"name":"Music & Foley","tracks":[bed,cue]}]));
    let session_path = folder.join("Delivery.scraft");
    h.state_mut().engine.execute("session.save", &json!({"path":session_path})).unwrap();
    let mut reopened = Engine::default();
    reopened.execute("session.open", &json!({"path":session_path})).unwrap();
    assert_eq!(query(&mut reopened), edited);
    let second = export(&mut reopened, "After.wav");
    let tagged = format!("audioContentID=\"{content_id}\" audioContentName=\"Music &amp; Foley\"");
    let content = second.split_once(&tagged).unwrap().1.split_once("</audioContent>").unwrap().0;
    assert!(content.contains("<audioObjectIDRef>AO_1001</audioObjectIDRef>"));
    assert!(content.contains("<audioObjectIDRef>AO_1002</audioObjectIDRef>"));
    assert!(!content.contains("AO_1003"));
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn the_renderer_writes_the_chosen_delivery_group_and_leaves_other_object_pcm_out() {
    use soundcraft_time::Range;
    let mut engine = Engine::default();
    let session = engine.session_mut();
    session.timecode_start = 48_000;
    session.edit.selection = Range::new(120, 1320);
    let mut tracks = Vec::new();
    for (name, at, amplitude) in [("Bed hit", 220, 0.125), ("Object hit", 540, 0.3), ("Other group", 900, 0.6)] {
        let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some(name));
        if name != "Bed hit" {
            session.edit.set_flag(&format!("object.{track}"), true);
        }
        let mut cue = vec![0.0; 2000];
        cue[at..at + 24].fill(amplitude);
        let source = io::add_source(session, name, craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![cue] }, None, FileFormat::Wav);
        let id = session.new_clip_id();
        edit::place_clip(session, track, Clip::audio(id, name, source, 0, 0, 2000));
        tracks.push(track);
    }
    let group = engine.execute("mix.delivery_group", &json!({"action":"create","name":"Effects delivery"})).unwrap()["id"].clone();
    let other = engine.execute("mix.delivery_group", &json!({"action":"create","name":"Other delivery"})).unwrap()["id"].clone();
    engine.execute("mix.delivery_group", &json!({"action":"assign","group":group,"tracks":tracks[..2]})).unwrap();
    engine.execute("mix.delivery_group", &json!({"action":"assign","group":other,"tracks":[tracks[2]]})).unwrap();
    let before = engine.session().to_json().unwrap();
    let folder = autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Delivery-Speakers").unwrap();
    let destination = folder.join("Effects.wav");
    let picked = destination.clone();
    let services = Services {
        pick_save: Some(Box::new(move |title, _| {
            assert_eq!(title, "Render Delivery Group");
            Some(picked.clone())
        })),
        ..Default::default()
    };
    let mut app = SoundApp::new(engine, None, services);
    app.run("window.renderer", json!({})).unwrap();
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1600.0, 1100.0)).build_ui_state(
            |ui, app| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(4);
    h.get_by_label("Delivery Groups").click();
    h.run_steps(2);
    h.get_by_role_and_label(Role::ComboBox, "Delivery Group").click();
    h.run_steps(2);
    h.get_by_role_and_label(Role::Button, "Effects delivery").click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::Button, "Render Delivery Group").click();
    h.run_steps(2);
    let file = std::fs::read(&destination).unwrap();
    let (metadata, audio) = craft_audio::decode(&file, Some("wav")).unwrap();
    assert_eq!((metadata.sample_rate, metadata.frames, metadata.channels), (48000, 1200, 6));
    assert_eq!(metadata.bwf.unwrap().time_reference, 48_120);
    let level = |at| audio.channels.iter().map(|channel| f32::abs(channel[at])).sum::<f32>();
    assert!(level(112) > 0.1 && level(432) > 0.2);
    assert_eq!(level(792), 0.0);
    assert_eq!(h.state().engine.session().to_json().unwrap(), before);
    let repeated = h.state_mut().run("file.render_adm_group", json!({"path":destination,"group":group,"format":"5.1"}));
    assert!(repeated.is_err());
    assert_eq!(std::fs::read(&destination).unwrap(), file);
    std::fs::remove_dir_all(folder).unwrap();
}
