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
