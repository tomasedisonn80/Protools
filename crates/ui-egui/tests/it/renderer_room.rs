use egui::{Color32, Pos2, Shape, vec2};
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_model::{Clip, FileFormat};
use soundcraft_time::Range;
use soundcraft_ui_egui::{Services, SoundApp};

fn open_room() -> Harness<'static, SoundApp> {
    let mut engine = Engine::default();
    engine.execute("setup.main_format", &json!({"format":"7.1.4"})).unwrap();
    for (name, x, y, z, amplitude) in [("Low fixture", -0.25, 0.4, 0.2, 0.125), ("High fixture", 0.25, 0.4, 0.75, 0.25)] {
        engine.execute("track.new", &json!({"name": name, "format":"mono"})).unwrap();
        let track = engine.session().track_by_name(name).unwrap().id;
        engine.execute("mix.surround_pan", &json!({"track":track, "x":x, "y":y, "z":z})).unwrap();
        let session = engine.session_mut();
        session.edit.set_flag(&format!("object.{}", track.0), true);
        let source = soundcraft_engine::io::add_source(
            session,
            name,
            craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![amplitude; 1024]] },
            None,
            FileFormat::Wav,
        );
        let clip = Clip::audio(session.new_clip_id(), name, source, 0, 0, 1024);
        session.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(clip);
    }
    let mut app = SoundApp::new(engine, None, Services::default());
    app.run("window.renderer", json!({"value":true})).unwrap();
    let mut harness =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1280.0, 900.0)).build_ui_state(
            |ui, app| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            app,
        );
    harness.run_steps(4);
    harness
}

fn object_centers(harness: &Harness<'_, SoundApp>) -> Vec<Pos2> {
    let expected_color = Color32::from_rgb(240, 180, 60);
    harness
        .output()
        .shapes
        .iter()
        .filter_map(|item| match &item.shape {
            Shape::Circle(circle) if circle.fill == expected_color => Some(circle.center),
            _ => None,
        })
        .collect()
}

fn mix(harness: &Harness<'_, SoundApp>) -> Vec<Vec<f32>> {
    soundcraft_mix::render_range(harness.state().engine.session(), Range::new(0, 1024), 128)
}

#[test]
fn renderer_projects_the_same_objects_from_top_side_and_tilted_views() {
    let mut harness = open_room();
    let original = harness.state().engine.session().tracks.clone();
    let top = object_centers(&harness);
    assert_eq!(top.len(), 2);
    assert!(top[0].x < top[1].x);
    assert_eq!(top[0].y, top[1].y);
    harness.get_by_label("Side View").click();
    harness.run_steps(2);
    let side = object_centers(&harness);
    assert_eq!(side.len(), 2);
    assert_eq!(side[0].x, side[1].x);
    assert!(side[0].y > side[1].y);
    harness.get_by_label("Tilted View").click();
    harness.run_steps(2);
    let tilted = object_centers(&harness);
    assert_eq!(tilted.len(), 2);
    assert!(tilted[0].x < tilted[1].x && tilted[0].y > tilted[1].y);
    assert!((tilted[0].y - tilted[1].y) < (side[0].y - side[1].y));
    assert_eq!(harness.state().engine.session().tracks, original);
}

#[test]
fn renderer_switches_speaker_grid_and_blank_guides_without_changing_pcm() {
    let mut harness = open_room();
    let reference = mix(&harness);
    assert!(reference.iter().flatten().any(|sample| sample.abs() > 0.01));
    let markers = |harness: &Harness<'_, SoundApp>| {
        let shapes = &harness.output().shapes;
        let speakers = shapes
            .iter()
            .filter(|item| matches!(&item.shape, Shape::Circle(circle) if circle.stroke.color == Color32::from_rgb(150, 160, 170)))
            .count();
        let grid = shapes
            .iter()
            .filter(|item| matches!(&item.shape, Shape::LineSegment { stroke, .. } if stroke.color == Color32::from_rgb(55, 72, 85)))
            .count();
        (speakers, grid)
    };
    let objects = object_centers(&harness);
    assert_eq!(markers(&harness), (12, 0));
    harness.get_by_label("Room Grid").click();
    harness.run_steps(2);
    assert_eq!(markers(&harness), (0, 10));
    assert_eq!(object_centers(&harness), objects);
    assert_eq!(mix(&harness), reference);
    harness.get_by_label("Blank Room").click();
    harness.run_steps(2);
    assert_eq!(markers(&harness), (0, 0));
    assert_eq!(object_centers(&harness), objects);
    assert_eq!(mix(&harness), reference);
    harness.state_mut().run("window.renderer", json!({"value":false})).unwrap();
    harness.run_steps(3);
    harness.state_mut().run("window.renderer", json!({"value":true})).unwrap();
    harness.run_steps(3);
    assert_eq!(markers(&harness), (0, 0));
}

#[test]
fn output_window_edits_anchor_rotation_scale_and_independent_channel_coordinates() {
    use egui::accesskit::Role;
    use soundcraft_model::spatial_cluster::SpatialCluster;
    let mut engine = Engine::default();
    engine.execute("setup.main_format", &json!({"format":"7.1.4"})).unwrap();
    engine.execute("track.new", &json!({"name":"Spatial stem","format":"stereo"})).unwrap();
    let track = engine.session().track_by_name("Spatial stem").unwrap().id;
    let mut app = SoundApp::new(engine, None, Services::default());
    app.ui.output_windows.push(track);
    let mut harness =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1280.0, 900.0)).build_ui_state(
            |ui, app| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            app,
        );
    harness.run_steps(4);
    harness.get_by_label("Spatial Cluster").click();
    harness.run_steps(4);
    harness.get_by_role_and_label(Role::CheckBox, "Use Spatial Cluster").click();
    harness.run_steps(3);
    for (label, value) in [("Anchor Height", 0.25), ("Rotation (degrees)", 90.0), ("Width Scale", 2.0)] {
        harness.get_by_role_and_label(Role::SpinButton, label).set_value_accesskit(value);
        harness.run_steps(2);
    }
    harness.get_by_label("Channel L").click();
    harness.run_steps(4);
    harness.get_by_role_and_label(Role::CheckBox, "Link L to anchor").click();
    harness.run_steps(3);
    harness.get_by_role_and_label(Role::SpinButton, "Room X").set_value_accesskit(-0.4);
    harness.run_steps(3);
    let session = harness.state().engine.session();
    let stored = SpatialCluster::read(&session.edit, track, session.track(track).unwrap().format);
    assert!(stored.enabled);
    assert_eq!((stored.anchor[2], stored.angle, stored.scale), (0.25, 90.0, [2.0, 1.0, 1.0]));
    assert!(!stored.channels[0].linked);
    assert!((stored.position(0).unwrap()[0] + 0.4).abs() < 1.0e-5);
}

#[test]
fn output_window_switches_between_manual_and_position_derived_height() {
    use egui::accesskit::Role;
    let mut harness = open_room();
    harness.state_mut().run("window.renderer", json!({"value":false})).unwrap();
    let track = harness.state().engine.session().track_by_name("Low fixture").unwrap().id;
    harness.state_mut().ui.output_windows.push(track);
    harness.run_steps(4);
    harness.get_by_role_and_label(Role::ComboBox, "Height Mode").click();
    harness.run_steps(2);
    harness.get_by_label("Front Rises").click();
    harness.run_steps(3);
    harness.get_by_label("Automatic Height 70%");
    harness.get_by_role_and_label(Role::ComboBox, "Height Mode").click();
    harness.run_steps(2);
    harness.get_by_label("Manual Height").click();
    harness.run_steps(3);
    assert!(harness.query_by_label("Automatic Height 70%").is_none());
    assert_eq!(harness.state().engine.session().track(track).unwrap().mixer.surround.unwrap().z, 0.2);
}

#[test]
fn output_controls_expand_the_object_marker_without_moving_its_center() {
    use egui::accesskit::Role;
    let mut harness = open_room();
    let object_id = harness.state().engine.session().track_by_name("Low fixture").unwrap().id;
    let extent_markers = |harness: &Harness<'_, SoundApp>| {
        harness
            .output()
            .shapes
            .iter()
            .filter_map(|item| match &item.shape {
                Shape::Circle(circle) if circle.stroke.color == Color32::from_rgb(186, 126, 58) => Some((circle.center, circle.radius)),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let original = object_centers(&harness);
    assert!(extent_markers(&harness).is_empty());
    harness.state_mut().run("window.renderer", json!({"value":false})).unwrap();
    harness.state_mut().ui.output_windows.push(object_id);
    harness.run_steps(4);
    harness.get_by_role_and_label(Role::ComboBox, "Speaker Zone").click();
    harness.run_steps(3);
    harness.get_by_label("Front Speakers").click();
    harness.run_steps(3);
    harness.get_by_role_and_label(Role::Slider, "Object Extent").set_value_accesskit(85.0);
    harness.run_steps(3);
    let settings = soundcraft_model::object_presentation::ObjectPresentation::read(&harness.state().engine.session().edit, object_id);
    assert_eq!(settings.zone, soundcraft_model::object_presentation::SpeakerZone::Front);
    assert!((settings.extent - 0.85).abs() < 0.01);
    harness.state_mut().ui.output_windows.clear();
    harness.state_mut().run("window.renderer", json!({"value":true})).unwrap();
    harness.run_steps(4);
    let markers = extent_markers(&harness);
    assert_eq!(object_centers(&harness), original);
    assert_eq!(markers.len(), 1);
    assert_eq!(markers[0].0, original[0]);
    assert!(markers[0].1 > 25.0);
}

#[test]
fn the_output_side_contribution_control_moves_signal_into_neighboring_speakers() {
    use egui::accesskit::Role;
    use soundcraft_model::Speaker;
    let mut harness = open_room();
    harness.state_mut().run("window.renderer", json!({"value":false})).unwrap();
    let track = harness.state().engine.session().track_by_name("Low fixture").unwrap().id;
    let mute = harness.state().engine.session().track_by_name("High fixture").unwrap().id;
    harness.state_mut().run("mix.mute", json!({"track":mute,"value":true})).unwrap();
    harness.state_mut().run("mix.surround_pan", json!({"track":track,"x":-1.0,"y":0.0,"z":0.0})).unwrap();
    harness.state_mut().ui.output_windows.push(track);
    harness.run_steps(5);
    let index = |speaker| harness.state().engine.session().main_format().speakers().iter().position(|item| *item == speaker).unwrap();
    let (side, front, back) = (index(Speaker::Lss), index(Speaker::L), index(Speaker::Lrs));
    let before = mix(&harness);
    assert!(before[side][200] > 0.1);
    harness.get_by_role_and_label(Role::Slider, "Side Contribution").set_value_accesskit(0.0);
    harness.run_steps(3);
    let after = mix(&harness);
    assert_eq!(after[side][200], 0.0);
    assert!(after[front][200] > 0.035 && after[back][200] > 0.035);
    assert_eq!(harness.state().engine.session().track(track).unwrap().mixer.surround.unwrap().x, -1.0);
}

#[test]
fn the_output_window_sets_both_path_endpoints_and_discrete_routing() {
    use egui::accesskit::Role;
    use soundcraft_model::Speaker;
    let mut harness = open_room();
    harness.state_mut().run("window.renderer", json!({"value":false})).unwrap();
    let track = harness.state().engine.session().track_by_name("Low fixture").unwrap().id;
    let mute = harness.state().engine.session().track_by_name("High fixture").unwrap().id;
    harness.state_mut().run("mix.mute", json!({"track":mute,"value":true})).unwrap();
    harness.state_mut().run("mix.surround_pan", json!({"track":track,"x":0.5,"y":0.0,"z":0.0})).unwrap();
    harness.state_mut().ui.output_windows.push(track);
    harness.run_steps(4);
    harness.get_by_role_and_label(Role::ComboBox, "Surround Path").click();
    harness.run_steps(3);
    harness.get_by_label("Discrete Speakers").click();
    harness.run_steps(3);
    harness.get_by_role_and_label(Role::Slider, "Front Endpoint").set_value_accesskit(0.0);
    harness.run_steps(3);
    let pcm = mix(&harness);
    let room = harness.state().engine.session().main_format().speakers();
    let heard: Vec<_> = room.iter().copied().zip(pcm.iter()).filter(|(_, channel)| channel[200].abs() > 1e-5).map(|(speaker, _)| speaker).collect();
    assert_eq!(heard, [Speaker::C, Speaker::Rrs]);
    use soundcraft_model::surround_path::{Mode, SurroundPath};
    let path = SurroundPath::read(&harness.state().engine.session().edit, track);
    assert_eq!(path, SurroundPath { mode: Mode::Discrete, front: 0.0, rear: 1.0 });
}

#[test]
fn output_window_exposes_independent_front_rear_and_depth_divergence() {
    use egui::accesskit::Role;
    use soundcraft_model::{Speaker, surround_divergence::SurroundDivergence};
    let mut harness = open_room();
    harness.state_mut().run("window.renderer", json!({"value":false})).unwrap();
    let track = harness.state().engine.session().track_by_name("Low fixture").unwrap().id;
    let mute = harness.state().engine.session().track_by_name("High fixture").unwrap().id;
    harness.state_mut().run("mix.mute", json!({"track":mute,"value":true})).unwrap();
    harness.state_mut().run("mix.surround_pan", json!({"track":track,"x":-1.0,"y":1.0,"z":0.0})).unwrap();
    harness.state_mut().ui.output_windows.push(track);
    harness.run_steps(4);
    let right = harness.state().engine.session().main_format().speakers().iter().position(|speaker| *speaker == Speaker::R).unwrap();
    assert_eq!(mix(&harness)[right][200], 0.0);
    for (label, value) in [("Rear Divergence", 0.5), ("Front Divergence", 1.0), ("Front-to-Back Divergence", 0.25)] {
        harness.get_by_role_and_label(Role::Slider, label).set_value_accesskit(value);
        harness.run_steps(3);
    }
    assert!(mix(&harness)[right][200] > 0.02);
    assert_eq!(
        SurroundDivergence::read(&harness.state().engine.session().edit, track),
        SurroundDivergence { front: 1.0, rear: 0.5, depth: 0.25 }
    );
}

#[test]
fn output_window_writes_a_timed_glide_with_the_transport_running() {
    use egui::accesskit::Role;
    use soundcraft_model::{AutoParam, surround_automation::SurroundLane};

    let mut harness = open_room();
    harness.state_mut().run("window.renderer", json!({"value":false})).unwrap();
    let track = harness.state().engine.session().track_by_name("Low fixture").unwrap().id;
    harness.state_mut().ui.output_windows.push(track);
    harness.run_steps(4);
    harness.get_by_label("Pan Glide").click();
    harness.run_steps(3);
    harness.get_by_role_and_label(Role::Slider, "Glide Left–Right").set_value_accesskit(0.75);
    harness.run_steps(2);
    harness.get_by_role_and_label(Role::Slider, "Glide Front–Back").set_value_accesskit(-1.0);
    harness.run_steps(2);
    harness.state_mut().run("transport.play", json!({})).unwrap();
    harness.run_steps(2);
    harness.get_by_label("Write Glide").click();
    harness.run_steps(2);
    let session = harness.state().engine.session();
    let tr = session.track(track).unwrap();
    let read = |kind: SurroundLane| {
        let param = AutoParam::parse(kind.id()).unwrap();
        &tr.lane(&param).unwrap().points
    };
    let x = read(SurroundLane::LeftRight);
    let y = read(SurroundLane::FrontBack);
    for points in [x,y] {
        let [.., start, end] = points.as_slice() else { panic!("glide requires two breakpoints") };
        assert_eq!(end.at - start.at, 48_000);
    }
    assert_eq!(x.last().unwrap().value, 0.75);
    assert_eq!(y.last().unwrap().value, -1.0);
}

#[test]
fn output_window_commits_automatic_height_to_the_editable_height_lane() {
    use soundcraft_model::{AutoParam, surround_automation::SurroundLane, surround_height::HeightMode};

    let mut harness = open_room();
    harness.state_mut().run("window.renderer", json!({"value":false})).unwrap();
    let track = harness.state().engine.session().track_by_name("Low fixture").unwrap().id;
    for (at, value) in [(0, -1.0), (768, 1.0)] {
        harness.state_mut().run("automation.set_point", json!({"track":track,"param":SurroundLane::FrontBack.id(),"at":at,"value":value})).unwrap();
    }
    harness.state_mut().run("mix.surround_pan", json!({"track":track,"height_mode":"front_rises"})).unwrap();
    harness.state_mut().ui.output_windows.push(track);
    harness.run_steps(4);
    harness.get_by_label("Commit Height Automation").click();
    harness.run_steps(3);
    let session = harness.state().engine.session();
    assert_eq!(HeightMode::read(&session.edit,track), HeightMode::Manual);
    let lane = session.track(track).unwrap().lane(&AutoParam::parse(SurroundLane::Height.id()).unwrap()).unwrap();
    assert_eq!(lane.points.iter().map(|point| (point.at, point.value)).collect::<Vec<_>>(), [(0,0.0),(768,1.0)]);
}

#[test]
fn renderer_creates_repeatable_bed_and_object_input_paths_from_the_window() {
    let mut harness = open_room();
    harness.get_by_label("Create Renderer Inputs").click();
    harness.run_steps(2);
    let inputs = |harness: &Harness<'_, SoundApp>| {
        soundcraft_model::renderer_inputs::inputs(harness.state().engine.session())
            .map(|(address, bus)| (address, bus.id, bus.format.channels()))
            .collect::<Vec<_>>()
    };
    let before = inputs(&harness);
    assert_eq!(before.iter().map(|&(address, _, n)| (address,n)).collect::<Vec<_>>(),[(0,10),(1,1),(2,1),(3,2),(4,2)]);
    harness.get_by_label("Create Renderer Inputs").click();
    harness.run_steps(2);
    assert_eq!(inputs(&harness), before);
}

#[test]
fn renderer_object_output_selector_routes_two_tracks_to_distinct_inputs() {
    use egui::accesskit::Role;
    use soundcraft_model::Route;

    let mut harness = open_room();
    harness.get_by_label("Create Renderer Inputs").click();
    harness.run_steps(2);
    for (name,address) in [("Low fixture",1),("High fixture",2)] {
        let track = harness.state().engine.session().track_by_name(name).unwrap().id;
        harness.state_mut().run("edit.select", json!({"track":track,"start":0,"end":0})).unwrap();
        harness.run_steps(2);
        harness.get_by_role_and_label(Role::ComboBox, "Renderer Object Output").click();
        harness.run_steps(2);
        harness.get_by_label(&format!("{address} · Renderer Object {address}")).click();
        harness.run_steps(2);
        let session = harness.state().engine.session();
        let (_,bus) = soundcraft_model::renderer_inputs::inputs(session).find(|(number,_)| *number==address).unwrap();
        assert_eq!(session.track(track).unwrap().mixer.output, Route::Bus(bus.id));
    }
}

#[test]
fn renderer_can_share_an_object_and_promote_its_other_metadata_controller() {
    use egui::accesskit::Role;
    use soundcraft_model::{Route, renderer_inputs};

    let mut harness=open_room();
    harness.get_by_label("Create Renderer Inputs").click();
    harness.run_steps(2);
    let tracks=["Low fixture","High fixture"].map(|name| harness.state().engine.session().track_by_name(name).unwrap().id);
    for (index,track) in tracks.into_iter().enumerate() {
        harness.state_mut().run("edit.select",json!({"track":track,"start":0,"end":0})).unwrap();
        harness.run_steps(2);
        if index==1 {
            harness.get_by_label("Share Object Audio").click();
            harness.run_steps(2);
        }
        harness.get_by_role_and_label(Role::ComboBox,"Renderer Object Output").click();
        harness.run_steps(2);
        harness.get_by_label("1 · Renderer Object 1").click();
        harness.run_steps(2);
    }
    assert_eq!(renderer_inputs::object_controller(harness.state().engine.session(),1),Some(tracks[0]));
    harness.get_by_label("Make Metadata Controller").click();
    harness.run_steps(2);
    let session=harness.state().engine.session();
    assert_eq!(renderer_inputs::object_controller(session,1),Some(tracks[1]));
    assert_eq!(session.track(tracks[0]).unwrap().mixer.output,session.track(tracks[1]).unwrap().mixer.output);
    assert!(matches!(session.track(tracks[0]).unwrap().mixer.output,Route::Bus(_)));
}
