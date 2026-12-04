use super::file_comment::{Job, completed, live_label, start};
use crate::localization::{error_text, text};
use serde::Deserialize;
use serde_json::json;
use soundcraft_engine::io::WorkspaceFileVersion;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Default)]
pub(super) struct ChannelNameEditor {
    open: Option<Editor>,
    refocus: bool,
    saved: Option<PathBuf>,
}

struct Editor {
    path: PathBuf,
    reading: Option<Job>,
    writing: Option<Job>,
    draft: Option<Draft>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct ChannelNames {
    channels: BTreeMap<u16, String>,
    revision: WorkspaceFileVersion,
}

struct Draft {
    source: ChannelNames,
    channel: u16,
    name: String,
}

impl ChannelNameEditor {
    pub(super) fn control(&mut self, ui: &mut egui::Ui, selected: Option<&Path>) {
        let Some(path) = selected
            .filter(|path| path.extension().is_some_and(|ext| ["wav", "wave", "bwf", "rf64"].iter().any(|format| ext.eq_ignore_ascii_case(format))))
        else {
            return;
        };
        let button = ui.button(text("Edit Recorded Channel Names…"));
        if std::mem::take(&mut self.refocus) {
            button.request_focus();
        }
        if button.clicked() {
            let request = crate::dialogs::unicode(path)
                .map_err(|error| error.to_string())
                .and_then(|path| start(ui.ctx(), "workspace.recorded_channel_names", json!({"path":path})));
            let (reading, error) = match request {
                Ok(job) => (Some(job), None),
                Err(error) => (None, Some(error)),
            };
            self.open = Some(Editor { path: path.to_owned(), reading, writing: None, draft: None, error });
            self.saved = None;
        }
        if self.saved.as_deref() == Some(path) {
            live_label(ui, text("Recorded channel name saved."));
        }
    }

    pub(super) fn dialog(&mut self, ui: &mut egui::Ui) -> bool {
        let Some(editor) = &mut self.open else { return false };
        if editor.poll() {
            self.saved = Some(editor.path.clone());
            self.close();
            return true;
        }
        let modal = egui::Modal::new(ui.scope_id().with("workspace-channel-name")).show(ui.ctx(), |ui| editor.form(ui));
        if editor.writing.is_none() && (modal.inner || modal.should_close()) {
            self.close();
        }
        false
    }

    fn close(&mut self) {
        self.open = None;
        self.refocus = true;
    }
}

impl Editor {
    fn poll(&mut self) -> bool {
        let stopped = text("The recorded channel name operation stopped unexpectedly.");
        if let Some(result) = self.reading.as_ref().and_then(|job| completed(job, stopped)) {
            self.reading = None;
            match result.and_then(|report| serde_json::from_value::<ChannelNames>(report).map_err(|error| error.to_string())) {
                Ok(source) => {
                    if let Some((&channel, name)) = source.channels.first_key_value() {
                        self.draft = Some(Draft { name: name.clone(), channel, source });
                    }
                }
                Err(error) => self.error = Some(error),
            }
        }
        if let Some(result) = self.writing.as_ref().and_then(|job| completed(job, stopped)) {
            self.writing = None;
            match result {
                Ok(_) => return true,
                Err(error) => self.error = Some(error),
            }
        }
        false
    }

    fn form(&mut self, ui: &mut egui::Ui) -> bool {
        ui.set_width(390.0);
        ui.heading(text("Edit Recorded Channel Names"));
        ui.label(self.path.file_name().unwrap_or_default().to_string_lossy());
        if let Some(draft) = &mut self.draft {
            ui.add_enabled_ui(self.writing.is_none(), |ui| draft.fields(ui));
        }
        if self.reading.is_some() {
            live_label(ui, text("Reading recorded channel names…"));
        } else if self.writing.is_some() {
            live_label(ui, text("Saving recorded channel name…"));
        }
        if let Some(error) = &self.error {
            live_label(ui, &error_text(error));
        }
        ui.horizontal(|ui| {
            let draft = self.draft.as_ref().filter(|draft| draft.can_save() && self.writing.is_none());
            if ui.add_enabled(draft.is_some(), egui::Button::new(text("Save Channel Name"))).clicked()
                && let Some(draft) = draft
            {
                let request = crate::dialogs::unicode(&self.path).map_err(|error| error.to_string()).and_then(|path| {
                    let params = json!({
                        "path":path, "channel":draft.channel, "name":draft.name,
                        "expected_name":draft.source.channels[&draft.channel], "expected_revision":draft.source.revision,
                    });
                    start(ui.ctx(), "workspace.rename_recorded_channel", params)
                });
                match request {
                    Ok(job) => {
                        self.writing = Some(job);
                        self.error = None;
                    }
                    Err(error) => self.error = Some(error),
                }
            }
            ui.add_enabled(self.writing.is_none(), egui::Button::new(text("Cancel Channel Edit"))).clicked()
        })
        .inner
    }
}

impl Draft {
    fn can_save(&self) -> bool {
        let proposed = self.name.trim();
        !proposed.is_empty() && proposed.len() <= 256 && proposed != self.source.channels[&self.channel]
    }

    fn fields(&mut self, ui: &mut egui::Ui) {
        let current = self.channel;
        let label = |channel, name| crate::localized_format!("Channel {channel} — {name}", channel = channel, name = name);
        egui::ComboBox::from_label(text("Recorded Channel"))
            .selected_text(label(current, &self.source.channels[&current]))
            .show_ui(ui, |ui| {
                for (&channel, name) in &self.source.channels {
                    ui.selectable_value(&mut self.channel, channel, label(channel, name));
                }
            })
            .response
            .accessible_name(text("Recorded Channel"));
        if self.channel != current {
            self.name.clone_from(&self.source.channels[&self.channel]);
        }
        let label = ui.label(text("Recorded Channel Name"));
        ui.add(egui::TextEdit::singleline(&mut self.name).desired_width(f32::INFINITY).char_limit(256)).labelled_by(label.id);
    }
}
