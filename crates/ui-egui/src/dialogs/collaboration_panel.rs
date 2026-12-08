use crate::SoundApp;
use crate::localization::text;
use egui::{TextEdit, Ui};
use serde_json::{Value, json};

mod track_panel;

type Action = (&'static str, Value);

#[derive(Clone)]
pub(super) struct Panel {
    port: String,
    root: String,
    account: String,
    token: String,
    new_account: String,
    issued_token: Option<String>,
    new_project: String,
    invitee: String,
    message: String,
    selected: Option<u64>,
    projects: Value,
    snapshot: Value,
    feedback: Option<String>,
    tracks: track_panel::TrackPanel,
}

impl std::fmt::Debug for Panel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Sign-in and newly issued credentials are never included in dialog debug output.
        f.write_str("CollaborationPanel")
    }
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            port: "9956".into(),
            root: String::new(),
            account: String::new(),
            token: String::new(),
            new_account: String::new(),
            issued_token: None,
            new_project: String::new(),
            invitee: String::new(),
            message: String::new(),
            selected: None,
            projects: Value::Null,
            snapshot: Value::Null,
            feedback: None,
            tracks: Default::default(),
        }
    }
}

impl Panel {
    pub(super) fn show(&mut self, app: &mut SoundApp, ui: &mut Ui) {
        ui.collapsing(text("Project Collaboration"), |ui| {
            let status = app.run("collab.status", json!({})).unwrap_or_default();
            let signed_in = status["account"].as_str();
            let host = self.host(ui, status["host_port"].as_u64());
            let mut action = host.or(self.identity(ui, signed_in));
            if signed_in.is_some() {
                action = action.or(self.project_list(ui));
                if let Some(id) = self.selected {
                    action = action.or(self.project(ui, id, signed_in.unwrap_or_default()));
                }
            }
            if let Some((id, params)) = action {
                self.run(app, id, params);
            }
            if let Some(message) = &self.feedback {
                let response = ui.label(message);
                response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Status, true, message));
                ui.ctx().accesskit_node_builder(response.id, |node| node.set_live(egui::accesskit::Live::Polite));
            }
        });
    }

    fn host(&mut self, ui: &mut Ui, listening: Option<u64>) -> Option<Action> {
        ui.collapsing(text("Collaboration Host"), |ui| {
            let mut action = None;
            if let Some(port) = listening {
                ui.label(crate::localized_format!("Collaboration is listening on port {}", port));
                field(ui, "New Collaboration Account", &mut self.new_account, 32, false);
                ui.horizontal_wrapped(|ui| {
                    if ui.add_enabled(!self.new_account.is_empty(), egui::Button::new(text("Create Account"))).clicked() {
                        action = Some(("collab.account_create", json!({"account":self.new_account})));
                    }
                    if let Some(token) = &self.issued_token
                        && ui.button(text("Copy New Account Token")).clicked()
                    {
                        ui.ctx().copy_text(token.clone());
                    }
                    if ui.button(text("Stop Collaboration Host")).clicked() {
                        action = Some(("collab.host_stop", json!({})));
                    }
                });
            } else {
                field(ui, "Private Host Folder", &mut self.root, 4096, false);
                let port = self.port.parse::<u16>().ok();
                if ui.add_enabled(!self.root.is_empty() && port.is_some(), egui::Button::new(text("Start Collaboration Host"))).clicked() {
                    action = Some(("collab.host_start", json!({"root":self.root,"port":port})));
                }
            }
            action
        })
        .body_returned
        .flatten()
    }

    fn identity(&mut self, ui: &mut Ui, account: Option<&str>) -> Option<Action> {
        if let Some(account) = account {
            ui.label(crate::localized_format!("Signed in as {}", account));
            return ui.button(text("Sign Out of Collaboration")).clicked().then(|| ("collab.sign_out", json!({})));
        }
        field(ui, "Collaboration Port", &mut self.port, 5, false);
        field(ui, "Collaboration Account", &mut self.account, 32, false);
        field(ui, "Account Token", &mut self.token, 64, true);
        let port = self.port.parse::<u16>().ok();
        ui.add_enabled(
            port.is_some_and(|p| p > 0) && !self.account.is_empty() && self.token.len() == 64,
            egui::Button::new(text("Sign In to Collaboration")),
        )
        .clicked()
        .then(|| ("collab.sign_in", json!({"port":port,"account":self.account,"token":self.token})))
    }

    fn project_list(&mut self, ui: &mut Ui) -> Option<Action> {
        ui.heading(text("Collaboration Projects"));
        let mut action = None;
        field(ui, "Collaboration Project Name", &mut self.new_project, 100, false);
        ui.horizontal_wrapped(|ui| {
            if ui.button(text("Refresh Projects")).clicked() {
                action = Some(("collab.projects", json!({})));
            }
            if ui.add_enabled(!self.new_project.trim().is_empty(), egui::Button::new(text("Create Collaboration Project"))).clicked() {
                action = Some(("collab.project_create", json!({"name":self.new_project})));
            }
        });
        egui::ScrollArea::vertical().id_salt("collaboration-projects").max_height(120.0).show(ui, |ui| {
            for row in list(&self.projects["projects"]) {
                let (Some(id), Some(name)) = (row["id"].as_u64(), row["name"].as_str()) else { continue };
                if ui.selectable_label(self.selected == Some(id), name).clicked() {
                    action = Some(("collab.sync", json!({"project":id})));
                }
            }
            for invite in list(&self.projects["invitations"]) {
                let name = invite["name"].as_str().unwrap_or_default();
                if ui.button(crate::localized_format!("Accept invitation to {}", name)).clicked() {
                    action = Some(("collab.accept", json!({"project":invite["project"],"invitation":invite["invitation"]})));
                }
            }
        });
        action
    }

    fn project(&mut self, ui: &mut Ui, id: u64, account: &str) -> Option<Action> {
        let mut action = None;
        let owner = self.snapshot["project"]["owner"].as_bool().unwrap_or_default();
        ui.separator();
        ui.heading(self.snapshot["project"]["name"].as_str().unwrap_or_default());
        ui.horizontal_wrapped(|ui| {
            if ui.button(text("Synchronize Collaboration Project")).clicked() {
                action = Some(("collab.sync", json!({"project":id})));
            }
            if !owner && ui.button(text("Leave Collaboration Project")).clicked() {
                action = Some(("collab.leave", json!({"project":id})));
            }
        });
        let members = owner.then(|| self.members(ui, id, account)).flatten();
        let chat = self.chat(ui, id);
        let history = self.history(ui, id);
        let tracks = self.tracks.show(ui, id, account, owner);
        action.or(members).or(chat).or(history).or(tracks)
    }

    fn members(&mut self, ui: &mut Ui, id: u64, account: &str) -> Option<Action> {
        ui.collapsing(text("Project Members and Invitations"), |ui| {
            let mut action = None;
            field(ui, "Invite Account", &mut self.invitee, 32, false);
            if ui.add_enabled(!self.invitee.is_empty(), egui::Button::new(text("Invite Project Collaborator"))).clicked() {
                action = Some(("collab.invite", json!({"project":id,"recipient":self.invitee})));
            }
            for member in list(&self.snapshot["members"]).filter_map(Value::as_str).filter(|&name| name != account) {
                if ui.button(crate::localized_format!("Remove collaborator {}", member)).clicked() {
                    action = Some(("collab.remove", json!({"project":id,"member":member})));
                }
            }
            for invite in list(&self.snapshot["invitations"]) {
                if ui.button(crate::localized_format!("Revoke invitation for {}", invite["recipient"].as_str().unwrap_or_default())).clicked() {
                    action = Some(("collab.revoke", json!({"project":id,"invitation":invite["id"]})));
                }
            }
            action
        })
        .body_returned
        .flatten()
    }

    fn chat(&mut self, ui: &mut Ui, id: u64) -> Option<Action> {
        ui.collapsing(text("Project Messages"), |ui| {
            egui::ScrollArea::vertical().id_salt("collaboration-chat").max_height(180.0).show(ui, |ui| {
                for row in list(&self.snapshot["messages"]) {
                    ui.label(format!("{} · {}", row["from"].as_str().unwrap_or_default(), row["body"].as_str().unwrap_or_default()));
                }
            });
            field(ui, "Project Message", &mut self.message, 2_000, false);
            ui.add_enabled(!self.message.trim().is_empty(), egui::Button::new(text("Post Project Message")))
                .clicked()
                .then(|| ("collab.message", json!({"project":id,"body":self.message})))
        })
        .body_returned
        .flatten()
    }

    fn history(&mut self, ui: &mut Ui, id: u64) -> Option<Action> {
        ui.collapsing(text("Project Transaction History"), |ui| {
            let revision = self.snapshot["conductor"]["revision"].as_u64();
            let mut action = None;
            ui.horizontal_wrapped(|ui| {
                if ui.button(text("Publish Project Tempo and Meter")).clicked() {
                    action = Some(("collab.publish_conductor", json!({"project":id,"base":revision.unwrap_or(0)})));
                }
                if ui.add_enabled(revision.is_some(), egui::Button::new(text("Apply Project Tempo and Meter"))).clicked() {
                    action = Some(("collab.apply_conductor", json!({"project":id,"revision":revision})));
                }
            });
            egui::ScrollArea::vertical().id_salt("collaboration-history").max_height(180.0).show(ui, |ui| {
                for row in list(&self.snapshot["history"]) {
                    let state = if row["outcome"] == "accepted" { text("Accepted") } else { text("Revision conflict") };
                    let author = row["author"].as_str().unwrap_or_default();
                    ui.label(format!("#{} · {author} · {state} · {}", row["number"], row["revision"]));
                }
            });
            action
        })
        .body_returned
        .flatten()
    }

    fn run(&mut self, app: &mut SoundApp, command: &str, params: Value) {
        self.feedback = None;
        if command.starts_with("collab.track") {
            self.tracks.run(app, command, params);
            return;
        }
        let value = match app.run(command, params) {
            Ok(value) => value,
            Err(e) => {
                self.report_error(e);
                if command == "collab.sync" {
                    self.selected = None;
                    self.snapshot = Value::Null;
                }
                return;
            }
        };
        match command {
            "collab.host_start" => self.port = value["port"].as_u64().map(|p| p.to_string()).unwrap_or_default(),
            "collab.account_create" => self.issued_token = value["token"].as_str().map(str::to_owned),
            "collab.host_stop" => self.issued_token = None,
            "collab.sign_out" => {
                self.projects = Value::Null;
                self.snapshot = Value::Null;
                self.selected = None;
                self.token.clear();
            }
            "collab.sign_in" | "collab.project_create" | "collab.accept" | "collab.leave" => {
                self.new_project.clear();
                self.token.clear();
                if command == "collab.leave" {
                    self.selected = None;
                    self.snapshot = Value::Null;
                }
                self.refresh(app, None);
            }
            "collab.projects" => {
                if self.selected.is_some_and(|id| !list(&value["projects"]).any(|row| row["id"] == id)) {
                    self.selected = None;
                    self.snapshot = Value::Null;
                }
                self.projects = value;
            }
            "collab.sync" => self.set_snapshot(value),
            "collab.apply_conductor" => self.feedback = Some(text("Applied project tempo and meter").into()),
            _ => {
                self.message.clear();
                self.invitee.clear();
                if value["outcome"] == "conflict" {
                    self.feedback = Some(text("A newer conductor revision already exists").into());
                }
                self.refresh(app, self.selected);
            }
        }
    }

    fn refresh(&mut self, app: &mut SoundApp, project: Option<u64>) {
        let (command, params) = project.map_or(("collab.projects", json!({})), |id| ("collab.sync", json!({"project":id})));
        match app.run(command, params) {
            Ok(value) if project.is_some() => self.set_snapshot(value),
            Ok(value) => self.projects = value,
            Err(error) => {
                if project.is_some() {
                    self.selected = None;
                    self.snapshot = Value::Null;
                }
                self.report_error(error);
            }
        }
    }

    fn set_snapshot(&mut self, value: Value) {
        let id = value["project"]["id"].as_u64();
        if id != self.selected {
            self.tracks = Default::default();
        }
        self.selected = id;
        self.snapshot = value;
    }

    fn report_error(&mut self, error: String) {
        self.feedback = Some(crate::localization::error_text(&error));
    }
}

fn field(ui: &mut Ui, label: &str, value: &mut String, limit: usize, password: bool) {
    let label = ui.label(text(label));
    ui.add(TextEdit::singleline(value).char_limit(limit).desired_width(215.0).password(password)).labelled_by(label.id);
}

fn list(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Services;
    use egui_kittest::{Harness, kittest::Queryable};
    use soundcraft_engine::Engine;

    #[test]
    fn collaboration_project_list_leaves_only_the_selected_membership() {
        let _palette = crate::theme::lock_test_palette();
        struct Scratch(std::path::PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let directory = Scratch(soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "sc-leave-project").unwrap());
        let mut host = Engine::default();
        let port = host.execute("collab.host_start", &json!({"root":directory.0,"port":0})).unwrap()["port"].as_u64().unwrap();
        let mut connect = |account: &str| {
            let registration = host.execute("collab.account_create", &json!({"account":account})).unwrap();
            let mut e = Engine::default();
            e.execute("collab.sign_in", &json!({"port":port,"account":account,"token":registration["token"]})).unwrap();
            e
        };
        let mut owner = connect("owner");
        let mut keeper = connect("keeper");
        let mut guest = connect("guest");
        let project = owner.execute("collab.project_create", &json!({"name":"Generated Quartet"})).unwrap()["id"].as_u64().unwrap();
        for (name, peer) in [("keeper", &mut keeper), ("guest", &mut guest)] {
            let invite = owner.execute("collab.invite", &json!({"project":project,"recipient":name})).unwrap();
            peer.execute("collab.accept", &json!({"project":project,"invitation":invite["invitation"]})).unwrap();
        }
        let second = guest.execute("collab.project_create", &json!({"name":"Guest's own session"})).unwrap()["id"].as_u64().unwrap();

        let mut h = Harness::builder()
            .with_size(egui::vec2(1000.0, 720.0))
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, false);
            })
            .build_ui_state(
                |ui, (panel, app): &mut (Panel, SoundApp)| panel.show(app, ui),
                (Panel::default(), SoundApp::new(guest, None, Services::default())),
            );
        h.run_steps(2);
        h.get_by_label("Project Collaboration").click();
        h.run_steps(2);
        h.get_by_label("Refresh Projects").click();
        h.run_steps(2);
        h.get_by_label("Generated Quartet").click();
        h.run_steps(2);
        h.get_by_label("Leave Collaboration Project").click();
        h.run_steps(2);

        let (_, app) = h.state_mut();
        assert!(app.run("collab.sync", json!({"project":project})).is_err());
        assert!(app.run("collab.sync", json!({"project":second})).is_ok());
        for peer in [&mut owner, &mut keeper] {
            let retained = peer.execute("collab.sync", &json!({"project":project})).unwrap();
            assert_eq!(retained["members"], json!(["keeper", "owner"]));
        }
    }
}
