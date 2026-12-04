use super::*;
use crate::Services;
use egui_kittest::{Harness, kittest::Queryable};
use soundcraft_model::{ChannelFormat, Clip, FileFormat, Route, Session, TrackKind};
use soundcraft_time::Range;

#[test]
fn shared_mix_links_change_only_following_groups_and_survive_project_reopen() {
    let mut session = Session::default();
    let buses = ["Following output", "Local output"].map(|name| session.add_bus(name, ChannelFormat::Mono));
    let source = soundcraft_engine::io::add_source(
        &mut session,
        "Original group-link test tone",
        craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.25; 2048]] },
        None,
        FileFormat::Wav,
    );
    let tracks = ["Following lead", "Following companion", "Local lead", "Local companion"].map(|name| {
        let id = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some(name));
        let clip = Clip::audio(session.new_clip_id(), name, source, 0, 0, 2048);
        soundcraft_engine::edit::place_clip(&mut session, id, clip);
        id
    });
    let [following, following_peer, local, local_peer] = tracks;
    for (id, bus) in [following_peer, local_peer].into_iter().zip(buses) {
        session.track_mut(id).unwrap().mixer.output = Route::Bus(bus);
    }
    let mut app = SoundApp::new(soundcraft_engine::Engine::new(session), None, Services::default());
    let group = app.run("track.group", json!({"name": "Follower", "tracks": [following, following_peer], "mix_controls": ["volume"]})).unwrap();
    let group = soundcraft_model::GroupId(group["group"].as_u64().unwrap());
    app.run("track.group", json!({"name": "Independent", "tracks": [local, local_peer], "mix_controls": ["mute"]})).unwrap();
    assert!(app.dialogs.open_modify_group(&app.engine, group));
    let mut h = Harness::builder()
        .with_context_setup(|ctx| {
            crate::framework::install_headless(ctx);
            crate::fonts::install(ctx, false);
        })
        .with_size(vec2(900.0, 720.0))
        .build_ui_state(
            |ui, app: &mut SoundApp| {
                draw_all_group_row(app, ui);
                crate::dialogs::show(app, ui.ctx());
            },
            app,
        );
    h.run_steps(3);
    h.get_by_role_and_label(egui::Role::CheckBox, "Follow Shared Group Links").click();
    h.run_steps(2);
    h.get_by_role_and_label(egui::Role::Button, "OK").click();
    h.run_steps(3);

    let render = |session: &Session| buses.map(|bus| soundcraft_mix::render_bus(session, bus, Range::new(32, 96), 67)[0][0]);
    let mute = |engine: &mut soundcraft_engine::Engine, value| {
        engine.execute("mix.mute", &json!({"track": following, "value": value})).unwrap();
        engine.execute("mix.mute", &json!({"track": local, "value": value})).unwrap();
    };
    let app = h.state_mut();
    assert!(soundcraft_engine::group_links::follows_shared(app.engine.session().group(group).unwrap()));
    let audible = render(app.engine.session());
    assert!(audible[0] > 0.1 && audible[1] > 0.1);
    mute(&mut app.engine, true);
    assert_eq!(render(app.engine.session()), [0.0, 0.0]);
    mute(&mut app.engine, false);

    h.get_by_label("<ALL>").click_secondary();
    h.run_steps(2);
    h.get_by_label("Shared Group Link Settings").click();
    h.run_steps(2);
    h.get_by_role_and_label(egui::Role::CheckBox, "Mute").click();
    h.run_steps(2);
    h.get_by_role_and_label(egui::Role::Button, "OK").click();
    h.run_steps(3);
    let app = h.state_mut();
    assert!(!soundcraft_engine::group_links::shared_attributes(&app.engine.session().edit).contains(&"mute".into()));
    mute(&mut app.engine, true);
    assert_eq!(render(app.engine.session()), [audible[0], 0.0]);
    mute(&mut app.engine, false);

    let dir = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "soundcraft-shared-group-links").unwrap();
    let path = dir.join("Shared links.scraft");
    app.run("session.save_as", json!({"path": path})).unwrap();
    let mut reopened = soundcraft_engine::Engine::default();
    reopened.execute("session.open", &json!({"path": path})).unwrap();
    assert!(soundcraft_engine::group_links::follows_shared(reopened.session().group(group).unwrap()));
    mute(&mut reopened, true);
    assert_eq!(render(reopened.session()), [audible[0], 0.0]);
    reopened.execute("track.group_modify", &json!({"group": group, "follow_shared": false})).unwrap();
    assert_eq!(reopened.session().group(group).unwrap().attributes, ["volume"]);
    reopened.execute("mix.volume", &json!({"track": following, "db": -6.0})).unwrap();
    assert_eq!(reopened.session().track(following_peer).unwrap().mixer.volume_db, -6.0);
    std::fs::remove_dir_all(dir).unwrap();
}
