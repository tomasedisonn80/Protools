use crate::localization::{error_text, text};
use serde_json::json;
use soundcraft_engine::{Engine, EngineError};

#[derive(Default)]
pub(super) struct FolderCreation {
    form: Option<CreateFolder>,
}

struct CreateFolder {
    parent: String,
    name: String,
    error: Option<String>,
}

impl FolderCreation {
    pub(super) fn close(&mut self) {
        self.form = None;
    }

    pub(super) fn show(&mut self, ui: &mut egui::Ui, parent: &str, tools: impl FnOnce(&mut egui::Ui)) -> Option<String> {
        if self.form.as_ref().is_some_and(|form| form.parent != parent) {
            self.close();
        }
        let open = ui
            .horizontal_wrapped(|ui| {
                let button = ui.button(text("New Folder…"));
                tools(ui);
                button
            })
            .inner;
        let opened = open.clicked();
        if opened {
            self.form = Some(CreateFolder { parent: parent.into(), name: String::new(), error: None });
        }
        let form = self.form.as_mut()?;
        let (input, create, cancel) = ui
            .horizontal_wrapped(|ui| {
                let label = ui.label(text("Folder name"));
                let input = ui
                    .add(egui::TextEdit::singleline(&mut form.name).desired_width(140.0).event_filter(egui::EventFilter {
                        escape: true,
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        ..Default::default()
                    }))
                    .labelled_by(label.id);
                let create = ui.add_enabled(!form.name.trim().is_empty(), egui::Button::new(text("Create and Open"))).clicked();
                let cancel = ui.button(text("Cancel")).clicked();
                (input, create, cancel)
            })
            .inner;
        if opened {
            input.request_focus();
        }
        if input.changed() {
            form.error = None;
        }
        let enter = (input.has_focus() || input.lost_focus()) && ui.input(|input| input.key_pressed(egui::Key::Enter));
        let escape = input.has_focus() && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        if (create || enter) && !opened && !form.name.trim().is_empty() {
            match Engine::default().execute("workspace.create_folder", &json!({"parent": form.parent, "name": form.name})) {
                Ok(value) => {
                    self.close();
                    open.request_focus();
                    return value["path"].as_str().map(str::to_owned);
                }
                Err(error) => {
                    let message = match error {
                        EngineError::Io(message) => message,
                        other => other.to_string(),
                    };
                    form.error = Some(message);
                    input.request_focus();
                }
            }
        } else if cancel || escape {
            self.close();
            open.request_focus();
            return None;
        }
        if let Some(error) = &form.error {
            let notice = ui.label(error_text(error));
            ui.ctx().accesskit_node_builder(notice.id, |node| node.set_live(egui::accesskit::Live::Assertive));
        }
        None
    }
}
