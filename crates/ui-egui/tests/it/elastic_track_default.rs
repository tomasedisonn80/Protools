use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_ui_egui::{Services, SoundApp, framework};

#[test]
fn elastic_preference_applies_to_new_audio_from_the_track_dialog_only() {
    let mut app = SoundApp::new(Engine::default(), None, Services::default());
    app.run("track.new", json!({"name": "Existing audio"})).unwrap();
    app.ui.show_preferences = true;
    let mut h = Harness::builder().with_context_setup(framework::install_headless).with_size(egui::vec2(1400.0, 920.0)).build_ui_state(
        |ui, app: &mut SoundApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        app,
    );
    h.run_steps(4);
    h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Search").focus();
    h.step();
    h.event(egui::Event::Text("Elastic Audio for New Audio Tracks".into()));
    h.run_steps(2);
    h.get_by_label("Editing").click();
    h.run_steps(2);
    h.get_by_value("None").click();
    h.run_steps(2);
    h.get_by_label("Rhythmic").click();
    h.run_steps(2);
    assert_eq!(h.state().ui.new_audio_tracks_elastic, "none");
    h.get_by_label("OK").click();
    h.run_steps(2);
    assert_eq!(h.state().ui.new_audio_tracks_elastic, "rhythmic");
    let bytes = serde_json::to_vec(&h.state().ui).unwrap();
    let reopened: soundcraft_ui_egui::UiState = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(reopened.new_audio_tracks_elastic, "rhythmic");
    soundcraft_ui_egui::menus::invoke_menu(h.state_mut(), "track.new", "Track > New...");
    h.run_steps(3);
    h.get_by_role_and_label(egui::accesskit::Role::Button, "Create").click();
    h.run_steps(2);
    let app = h.state_mut();
    app.run("track.new", json!({"kind":"midi", "name":"Notes"})).unwrap();
    app.run("track.new_from_last", json!({"audio": true})).unwrap();
    app.run("track.new", json!({"elastic":"none", "name":"Explicitly disabled"})).unwrap();
    assert_eq!(
        app.engine.session().tracks.iter().map(|t| t.elastic.as_deref()).collect::<Vec<_>>(),
        [None, Some("rhythmic"), None, Some("rhythmic"), None]
    );
}
