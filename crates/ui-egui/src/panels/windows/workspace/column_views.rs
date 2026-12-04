use crate::localization::text;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const MAX_VIEWS: usize = 64;
const MIN_WIDTH: u16 = 48;
const MAX_WIDTH: u16 = 500;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Column {
    Name,
    Duration,
    SampleRate,
    Channels,
}

impl Column {
    pub(super) const ALL: [Self; 4] = [Self::Name, Self::Duration, Self::SampleRate, Self::Channels];

    pub(super) fn label(self) -> &'static str {
        text(match self {
            Self::Name => "Name",
            Self::Duration => "Duration",
            Self::SampleRate => "Sample Rate",
            Self::Channels => "Channels",
        })
    }
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize)]
struct Cell {
    column: Column,
    width: u16,
    visible: bool,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize)]
pub(super) struct Layout([Cell; 4]);

impl Default for Layout {
    fn default() -> Self {
        Self(std::array::from_fn(|index| Cell { column: Column::ALL[index], width: [180, 110, 110, 72][index], visible: true }))
    }
}

impl Layout {
    fn sanitized(mut self) -> Option<Self> {
        if !Column::ALL.into_iter().all(|column| self.0.iter().any(|cell| cell.column == column)) {
            return None;
        }
        for cell in &mut self.0 {
            cell.width = cell.width.clamp(MIN_WIDTH, MAX_WIDTH);
            cell.visible |= cell.column == Column::Name;
        }
        Some(self)
    }

    pub(super) fn needs_audio(self) -> bool {
        self.0.iter().any(|cell| cell.visible && cell.column != Column::Name)
    }

    pub(super) fn row<R>(self, ui: &mut egui::Ui, mut render: impl FnMut(&mut egui::Ui, Column) -> Option<R>) -> Option<R> {
        ui.horizontal(|ui| {
            let mut result = None;
            for cell in self.0.iter().filter(|cell| cell.visible) {
                let (rect, _) = ui.allocate_exact_size(egui::vec2(f32::from(cell.width), ui.spacing().interact_size.y), egui::Sense::hover());
                let mut cell_ui =
                    ui.new_child(egui::UiBuilder::new().id_salt(cell.column).max_rect(rect).layout(egui::Layout::left_to_right(egui::Align::Center)));
                cell_ui.set_clip_rect(ui.clip_rect().intersect(rect));
                let value = render(&mut cell_ui, cell.column);
                if value.is_some() {
                    result = value;
                }
            }
            result
        })
        .inner
    }
}

/// Named Workspace column views stored with the user's interface preferences.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(transparent)]
pub struct WorkspaceColumnViews(BTreeMap<String, Layout>);

impl WorkspaceColumnViews {
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

#[derive(Default)]
pub(super) struct Editor {
    pub(super) layout: Option<Layout>,
    expanded: bool,
    name: String,
    saved: bool,
}

impl Editor {
    pub(super) fn show(&mut self, ui: &mut egui::Ui, views: &mut WorkspaceColumnViews) {
        if ui.toggle_value(&mut self.expanded, text("Workspace Columns")).changed() && self.expanded && self.layout.is_none() {
            self.layout = Some(Layout::default());
        }
        if !self.expanded {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            if ui.button(text("Show Names Only")).clicked() {
                self.layout = None;
                self.saved = false;
            }
            if ui.button(text("Show Metadata Columns")).clicked() {
                self.layout = Some(Layout::default());
                self.saved = false;
            }
            ui.add_enabled_ui(!views.is_empty(), |ui| {
                ui.menu_button(text("Recall Column View"), |ui| {
                    for (name, layout) in &views.0 {
                        if let Some(layout) = layout.sanitized()
                            && ui.button(name).clicked()
                        {
                            self.layout = Some(layout);
                            self.name.clone_from(name);
                            self.saved = false;
                            ui.close();
                        }
                    }
                });
            });
        });
        let Some(layout) = &mut self.layout else { return };
        edit_columns(ui, layout);
        let label = ui.label(text("Column View Name"));
        ui.add(egui::TextEdit::singleline(&mut self.name).char_limit(64).desired_width(168.0)).labelled_by(label.id);
        let name = self.name.trim();
        let can_save = !name.is_empty() && (views.0.len() < MAX_VIEWS || views.0.contains_key(name));
        if ui.add_enabled(can_save, egui::Button::new(text("Save Column View"))).clicked() {
            views.0.insert(name.to_owned(), *layout);
            self.saved = true;
        }
        if self.saved {
            let notice = ui.label(text("Column view saved."));
            ui.ctx().accesskit_node_builder(notice.id, |node| node.set_live(egui::accesskit::Live::Polite));
        }
    }
}

fn edit_columns(ui: &mut egui::Ui, layout: &mut Layout) {
    let mut swap = None;
    for (index, cell) in layout.0.iter_mut().enumerate() {
        let column = cell.column.label();
        ui.push_id(cell.column, |ui| {
            ui.horizontal_wrapped(|ui| {
                let show = crate::localized_format!("Show {column} column", column = column);
                ui.add_enabled(cell.column != Column::Name, egui::Checkbox::new(&mut cell.visible, show));
                let width = ui.label(crate::localized_format!("{column} width", column = column));
                ui.add_enabled(cell.visible, egui::DragValue::new(&mut cell.width).range(MIN_WIDTH..=MAX_WIDTH)).labelled_by(width.id);
                let left = crate::localized_format!("Move {column} left", column = column);
                if ui.add_enabled(index > 0, egui::Button::new("←")).accessible_name(&left).on_hover_text(&left).clicked() {
                    swap = Some((index, index - 1));
                }
                let right = crate::localized_format!("Move {column} right", column = column);
                if ui.add_enabled(index < Column::ALL.len() - 1, egui::Button::new("→")).accessible_name(&right).on_hover_text(&right).clicked() {
                    swap = Some((index, index + 1));
                }
            });
        });
    }
    if let Some((from, to)) = swap {
        layout.0.swap(from, to);
    }
}

#[cfg(test)]
mod tests {
    use crate::{Services, SoundApp, UiState};
    use egui::accesskit::Role;
    use egui_kittest::{Harness, kittest::Queryable};
    use serde_json::json;
    use soundcraft_engine::{
        Engine,
        file_access::{AutomationRoots, confine},
    };
    use std::path::Path;
    use std::time::{Duration, Instant};

    fn workspace(settings: UiState) -> Harness<'static, SoundApp> {
        let mut app = SoundApp::new(Engine::default(), None, Services::default());
        app.ui = settings;
        app.run("window.workspace", json!({})).unwrap();
        let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(egui::vec2(1400.0, 950.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            app,
        );
        h.run_steps(3);
        h
    }

    fn wait_for(h: &mut Harness<'_, SoundApp>, label: &str) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while h.query_by_label(label).is_none() {
            h.step();
            assert!(Instant::now() < deadline, "Workspace did not display {label}");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn write_audio(folder: &Path, name: &str, rate: u32, sample: f32) -> Vec<u8> {
        let audio = craft_audio::AudioBuffer { sample_rate: rate, channels: vec![vec![sample; 9_600]] };
        let wav = craft_audio::encode(&audio, &craft_audio::EncodeOptions::default()).unwrap();
        std::fs::write(folder.join(name), &wav).unwrap();
        wav
    }

    #[test]
    fn workspace_saves_hidden_resized_and_reordered_columns_and_recalls_them_in_another_folder() {
        let fixture =
            soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Column-Views").unwrap().canonicalize().unwrap();
        let first = fixture.join("Arrival");
        let second = fixture.join("Departure");
        std::fs::create_dir(&first).unwrap();
        std::fs::create_dir(&second).unwrap();
        let arrival = write_audio(&first, "Close.wav", 48_000, 0.125);
        let departure = write_audio(&second, "Room.wav", 32_000, -0.375);
        let scope = AutomationRoots::new(&[&first, &second], &[] as &[&Path]).unwrap().unwrap();
        confine(Some(&scope), || {
            let settings = UiState { workspace_dir: first.to_str().unwrap().to_owned(), ..UiState::default() };
            let mut h = workspace(settings);
            h.get_by_label("Workspace Columns").click_accesskit();
            wait_for(&mut h, "48000 Hz");
            h.get_by_label("0.200 s");
            h.get_by_label("1 ch");
            let before_width = h.get_by_role_and_label(Role::ColumnHeader, "Sample Rate").rect().left()
                - h.get_by_role_and_label(Role::ColumnHeader, "Duration").rect().left();
            assert!(before_width > 0.0);

            h.get_by_label("Show Channels column").click_accesskit();
            h.run_steps(3);
            assert!(h.query_by_role_and_label(Role::ColumnHeader, "Channels").is_none());
            assert!(h.query_by_label("1 ch").is_none());
            h.get_by_label("Move Sample Rate left").click_accesskit();
            h.run_steps(3);
            h.get_by_role_and_label(Role::SpinButton, "Sample Rate width").set_value_accesskit(156.0);
            h.run_steps(3);
            let saved_width = h.get_by_role_and_label(Role::ColumnHeader, "Duration").rect().left()
                - h.get_by_role_and_label(Role::ColumnHeader, "Sample Rate").rect().left();
            assert!(saved_width > before_width + 30.0);

            h.get_by_role_and_label(Role::TextInput, "Column View Name").focus();
            h.run_steps(2);
            h.event(egui::Event::Text("Speech Review".into()));
            h.run_steps(2);
            h.get_by_label("Save Column View").click_accesskit();
            wait_for(&mut h, "Column view saved.");
            let mut settings: UiState = serde_json::from_slice(&serde_json::to_vec(&h.state().ui).unwrap()).unwrap();
            assert!(h.state().engine.session().sources.is_empty());
            drop(h);

            settings.workspace_dir = second.to_str().unwrap().to_owned();
            let mut reopened = workspace(settings);
            assert!(reopened.query_by_label("32000 Hz").is_none());
            reopened.get_by_label("Workspace Columns").click_accesskit();
            wait_for(&mut reopened, "32000 Hz");
            assert!(
                reopened.get_by_role_and_label(Role::ColumnHeader, "Duration").rect().left()
                    < reopened.get_by_role_and_label(Role::ColumnHeader, "Sample Rate").rect().left()
            );
            reopened.get_by_label("Recall Column View").click_accesskit();
            wait_for(&mut reopened, "Speech Review");
            reopened.get_by_role_and_label(Role::Button, "Speech Review").click_accesskit();
            reopened.run_steps(3);
            reopened.get_by_label("32000 Hz");
            reopened.get_by_label("0.300 s");
            reopened.get_by_label("🔊 Room.wav");
            assert!(reopened.query_by_role_and_label(Role::ColumnHeader, "Channels").is_none());
            assert!(reopened.query_by_label("1 ch").is_none());
            let width = reopened.get_by_role_and_label(Role::ColumnHeader, "Duration").rect().left()
                - reopened.get_by_role_and_label(Role::ColumnHeader, "Sample Rate").rect().left();
            assert!((width - saved_width).abs() < 1.0);
            assert!(reopened.state().engine.session().sources.is_empty());
            assert_eq!(std::fs::read(first.join("Close.wav")).unwrap(), arrival);
            assert_eq!(std::fs::read(second.join("Room.wav")).unwrap(), departure);
        });
        std::fs::remove_dir_all(fixture).unwrap();
    }
}
