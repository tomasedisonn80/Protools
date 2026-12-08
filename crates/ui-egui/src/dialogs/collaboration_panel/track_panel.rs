use super::{Action, list};
use crate::{SoundApp, localization::text};
use egui::Ui;
use serde_json::{Value, json};

#[derive(Clone, Debug, Default)]
pub(super) struct TrackPanel {
    rows: Value,
    review: Option<Review>,
    feedback: Option<String>,
}

#[derive(Clone, Debug)]
struct Review {
    key: String,
    data: Value,
}

impl TrackPanel {
    pub(super) fn show(&mut self, ui: &mut Ui, project: u64, account: &str, project_owner: bool) -> Option<Action> {
        ui.collapsing(text("Shared Audio Tracks"), |ui| {
            let mut action = None;
            ui.horizontal_wrapped(|ui| {
                if ui.button(text("Refresh Shared Tracks")).clicked() {
                    action = Some(("collab.tracks", json!({"project":project})));
                }
                if ui.button(text("Share Selected Audio Track")).clicked() {
                    action = Some(("collab.track_share", json!({"project":project})));
                }
            });
            if let Some(result) = self.rows(ui, project, account, project_owner) {
                action = Some(result);
            }
            if let Some(review) = &self.review
                && let Some(result) = review.show(ui, project)
            {
                action = Some(result);
            }
            if let Some(message) = &self.feedback {
                let resp = ui.label(message);
                resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Status, true, message));
                ui.ctx().accesskit_node_builder(resp.id, |node| node.set_live(egui::accesskit::Live::Polite));
            }
            action
        })
        .body_returned
        .flatten()
    }

    fn rows(&self, ui: &mut Ui, project: u64, account: &str, project_owner: bool) -> Option<Action> {
        let mut action = None;
        egui::ScrollArea::vertical().id_salt("shared-track-list").max_height(185.0).show(ui, |ui| {
            for row in list(&self.rows["tracks"]) {
                let Some(key) = row["key"].as_str() else { continue };
                let name = row["name"].as_str().unwrap_or_default();
                let owner = row["owner"].as_str().unwrap_or_default();
                ui.push_id(key, |ui| {
                    ui.label(crate::localized_format!("{} · owner {}", name, owner));
                    ui.horizontal_wrapped(|ui| {
                        if owner == account {
                            let bound = row["local_track"].as_u64().is_some();
                            if ui.add_enabled(bound, egui::Button::new(text("Publish Shared Track Revision"))).clicked() {
                                action = Some(("collab.track_publish", json!({"project":project,"key":key})));
                            }
                        } else if ui.button(text("Request Shared Track Ownership")).clicked() {
                            action = Some(("collab.track_request_ownership", json!({"project":project,"key":key})));
                        }
                        if owner == account || project_owner {
                            for member in list(&row["requests"]).filter_map(Value::as_str) {
                                if ui.button(crate::localized_format!("Transfer track to {}", member)).clicked() {
                                    action = Some(("collab.track_transfer_ownership", json!({"project":project,"key":key,"member":member})));
                                }
                            }
                        }
                    });
                    for version in row["revisions"].as_array().into_iter().flatten().rev() {
                        let Some(revision) = version["revision"].as_u64() else { continue };
                        let author = version["author"].as_str().unwrap_or_default();
                        if ui.button(crate::localized_format!("Review revision {} by {}", revision, author)).clicked() {
                            action = Some(("collab.track_review", json!({"project":project,"key":key,"revision":revision})));
                        }
                    }
                });
                ui.separator();
            }
        });
        action
    }

    pub(super) fn run(&mut self, app: &mut SoundApp, command: &str, params: Value) {
        self.feedback = None;
        let project = params["project"].clone();
        let review_key = (command == "collab.track_review").then(|| params["key"].as_str().map(str::to_owned)).flatten();
        let result = match app.run(command, params) {
            Ok(value) => value,
            Err(error) => {
                self.feedback = Some(crate::localization::error_text(&error));
                return;
            }
        };
        if let Some(key) = review_key {
            self.review = Some(Review { key, data: result });
            return;
        }
        self.review = None;
        if command == "collab.tracks" {
            self.rows = result;
            return;
        }
        if command == "collab.track_apply" {
            self.feedback = Some(text("Applied the chosen track revision").into());
        }
        match app.run("collab.tracks", json!({"project":project})) {
            Ok(value) => self.rows = value,
            Err(error) => self.feedback = Some(crate::localization::error_text(&error)),
        }
    }
}

impl Review {
    fn show(&self, ui: &mut Ui, project: u64) -> Option<Action> {
        let data = &self.data;
        let revision = data["revision"].as_u64()?;
        ui.separator();
        ui.heading(crate::localized_format!("Review shared track revision {}", revision));
        let local = &data["local"];
        let conflict = data["conflict"].as_bool().unwrap_or_default();
        ui.columns(2, |cols| {
            cols[0].label(text("Local Track Version"));
            if !local.is_null() {
                clip_rows(&mut cols[0], local, "local");
            }
            cols[1].label(text("Incoming Track Version"));
            clip_rows(&mut cols[1], &data["incoming"], "incoming");
        });
        if conflict {
            ui.label(text("Both versions have edits. The unchosen version will be kept as an inactive comparison track."));
            let resolution = ui
                .horizontal_wrapped(|ui| {
                    if ui.button(text("Keep Local Version")).clicked() {
                        Some("keep_local")
                    } else if ui.button(text("Use Incoming Version")).clicked() {
                        Some("use_incoming")
                    } else {
                        None
                    }
                })
                .inner?;
            Some(("collab.track_apply", json!({"project":project,"key":self.key,"revision":revision,"resolution":resolution})))
        } else {
            ui.button(text("Apply Shared Track Revision"))
                .clicked()
                .then(|| ("collab.track_apply", json!({"project":project,"key":self.key,"revision":revision})))
        }
    }
}

fn clip_rows(ui: &mut Ui, version: &Value, side: &str) {
    egui::ScrollArea::vertical().id_salt(("track-revision-clips", side)).max_height(100.0).show(ui, |ui| {
        for clip in list(&version["clips"]) {
            let name = clip["name"].as_str().unwrap_or_default();
            ui.label(crate::localized_format!("{} · starts at sample {} · {} samples", name, clip["at"], clip["length"]));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Services;
    use egui_kittest::{Harness, kittest::Queryable};
    use soundcraft_engine::Engine;
    use soundcraft_model::{ChannelFormat, Clip, FileFormat, TrackId, TrackKind};

    #[test]
    fn collaboration_track_panel_reviews_conflicting_positions_and_keeps_the_local_comparison() {
        let _palette = crate::theme::lock_test_palette();
        struct Scratch(std::path::PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let directory = Scratch(soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "sc-track-review").unwrap());
        let mut host = Engine::default();
        let port = host.execute("collab.host_start", &json!({"root":directory.0,"port":0})).unwrap()["port"].as_u64().unwrap();
        let mut connect = |account: &str| {
            let registration = host.execute("collab.account_create", &json!({"account":account})).unwrap();
            let mut engine = Engine::default();
            engine.execute("collab.sign_in", &json!({"port":port,"account":account,"token":registration["token"]})).unwrap();
            engine
        };
        let mut owner = connect("owner");
        let mut guest = connect("guest");
        let project = owner.execute("collab.project_create", &json!({"name":"Track Review"})).unwrap()["id"].as_u64().unwrap();
        let invite = owner.execute("collab.invite", &json!({"project":project,"recipient":"guest"})).unwrap();
        guest.execute("collab.accept", &json!({"project":project,"invitation":invite["invitation"]})).unwrap();
        let s = owner.session_mut();
        let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Voice"));
        let source = soundcraft_engine::io::add_source(
            s,
            "Original shared PCM",
            craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.25; 1024]] },
            None,
            FileFormat::Wav,
        );
        let clip = Clip::audio(s.new_clip_id(), "Voice clip", source, 0, 4096, 1024);
        soundcraft_engine::edit::place_clip(s, track, clip);
        let shared = owner.execute("collab.track_share", &json!({"project":project,"track":track})).unwrap();
        let received = guest.execute("collab.track_apply", &json!({"project":project,"key":shared["key"],"revision":shared["revision"]})).unwrap();
        let received = TrackId(received["track"].as_u64().unwrap());
        guest.session_mut().track_mut(received).unwrap().playlist_mut().unwrap().clips[0].start = 6144;
        owner.session_mut().track_mut(track).unwrap().playlist_mut().unwrap().clips[0].start = 8192;
        let sent = owner.execute("collab.track_publish", &json!({"project":project,"key":shared["key"]})).unwrap();
        let revision = sent["revision"].as_u64().unwrap();
        let mut h = Harness::builder()
            .with_size(egui::vec2(1000.0, 720.0))
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, false);
            })
            .build_ui_state(
                move |ui, (pane, app): &mut (TrackPanel, SoundApp)| {
                    if let Some((command, params)) = pane.show(ui, project, "guest", false) {
                        pane.run(app, command, params);
                    }
                },
                (TrackPanel::default(), SoundApp::new(guest, None, Services::default())),
            );
        h.run_steps(2);
        h.get_by_label("Shared Audio Tracks").click();
        h.run_steps(2);
        h.get_by_label("Refresh Shared Tracks").click();
        h.run_steps(2);
        h.get_by_label(&format!("Review revision {revision} by owner")).click();
        h.run_steps(2);
        h.get_by_label("Voice clip · starts at sample 6144 · 1024 samples");
        h.get_by_label("Voice clip · starts at sample 8192 · 1024 samples");
        h.get_by_label("Use Incoming Version").click();
        h.run_steps(2);
        let session = h.state().1.engine.session();
        assert_eq!(session.track(received).unwrap().clips()[0].start, 8192);
        let compare = session.tracks.iter().find(|t| t.id != received).unwrap();
        assert!(compare.inactive);
        assert_eq!(compare.clips()[0].start, 6144);
    }
}
