use crate::{SoundApp, localization::text};
use egui::{Context, Ui};
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_engine::io::{AudioFileProperties, FieldRecorderMetadata, audio_source_file, field_recorder_metadata, probe_audio_file_properties};
use soundcraft_model::{ClipId, SourceId, source_timestamp::source_user_timestamp};
use soundcraft_time::Range;
use std::sync::{Arc, OnceLock};

#[derive(Debug, Clone)]
pub struct SourceProperties {
    source: SourceId,
    timestamp: String,
    production: Option<FieldRecorderMetadata>,
    name: String,
    path: String,
    clip_range: Option<(String, Range, u32)>,
    file: Arc<OnceLock<Result<AudioFileProperties, String>>>,
}

impl SourceProperties {
    pub(super) fn open(engine: &Engine, ctx: &Context, id: SourceId, clip: Option<ClipId>) -> Option<Self> {
        let s = engine.session();
        let source = s.source(id)?;
        let clip_range = clip.and_then(|id| s.find_clip(id)).map(|(_, clip)| (clip.name.clone(), clip.range(), s.sample_rate.hz()));
        let mut props = Self {
            source: id,
            timestamp: source_user_timestamp(s, id).map(|samples| samples.to_string()).unwrap_or_default(),
            production: field_recorder_metadata(s, id),
            name: source.name.clone(),
            path: source.path.clone(),
            clip_range,
            file: Arc::new(OnceLock::new()),
        };
        match audio_source_file(engine, id) {
            Ok(path) => {
                props.path = path.to_string_lossy().into_owned();
                let result = Arc::clone(&props.file);
                let roots = soundcraft_engine::file_access::current();
                let ctx = ctx.clone();
                let worker = std::thread::Builder::new().name("audio-file-properties".into()).spawn(move || {
                    let probe = || probe_audio_file_properties(&path).map_err(|error| error.to_string());
                    let properties = if roots.is_some() {
                        soundcraft_engine::file_access::confine(roots.as_ref(), probe)
                    } else {
                        soundcraft_engine::file_access::unconfined(probe)
                    };
                    let _ = result.set(properties);
                    ctx.request_repaint();
                });
                if let Err(error) = worker {
                    let _ = props.file.set(Err(error.to_string()));
                }
            }
            Err(error) => {
                let _ = props.file.set(Err(error));
            }
        }
        Some(props)
    }

    pub(super) fn show(&mut self, app: &mut SoundApp, ui: &mut Ui, enter: bool) -> bool {
        ui.set_min_width(350.0);
        ui.set_max_width(520.0);
        ui.heading(&self.name);
        egui::Grid::new("source_file_properties").num_columns(2).striped(true).show(ui, |ui| {
            property(ui, "File Path", self.path.as_str());
            if let Some(Ok(info)) = self.file.get() {
                property(ui, "Original Sample Rate", format!("{} Hz", info.sample_rate));
                let frames = info.frames.map(|frames| frames.to_string());
                property(ui, "Original File Frames", frames.as_deref().unwrap_or(crate::localization::text("Unknown")));
                if let Some(frames) = info.frames.filter(|_| info.sample_rate > 0) {
                    let seconds = frames as f64 / f64::from(info.sample_rate);
                    property(ui, "Original File Duration", crate::localized_format!("{seconds:.3} s", seconds = seconds));
                }
                property(ui, "Original Channels", info.channels.to_string());
            }
        });
        match self.file.get() {
            Some(Ok(_)) => {}
            Some(Err(error)) => {
                ui.label(crate::localization::error_text(error));
            }
            None => {
                ui.label(crate::localization::text("Reading file properties…"));
            }
        }
        if let Some(metadata) = &self.production {
            show_production(ui, metadata);
        }
        if let Some((name, range, rate)) = &self.clip_range {
            ui.separator();
            ui.heading(crate::localization::text("Edited Clip"));
            egui::Grid::new("source_edited_clip").num_columns(2).striped(true).show(ui, |ui| {
                property(ui, "Clip Name", name.as_str());
                property(ui, "Clip Start", crate::localized_format!("{} samples", range.start));
                property(ui, "Clip Length", crate::localized_format!("{} samples", range.len()));
                property(ui, "Session Sample Rate", format!("{rate} Hz"));
            });
        }
        ui.separator();
        let editing_timestamp = self.user_timestamp_field(app, ui);
        ui.button(text("Close")).clicked() || enter && !editing_timestamp
    }

    fn user_timestamp_field(&mut self, app: &mut SoundApp, ui: &mut Ui) -> bool {
        ui.label(text("User timestamp (samples)"));
        let input = ui.text_edit_singleline(&mut self.timestamp).on_hover_text(text("Leave blank to clear the user timestamp."));
        let value = self.timestamp.trim();
        let position =
            value.parse::<i64>().ok().filter(|position| (-soundcraft_time::MAX_POSITION..=soundcraft_time::MAX_POSITION).contains(position));
        if ui.add_enabled(value.is_empty() || position.is_some(), egui::Button::new(text("Apply Timestamp"))).clicked() {
            let _ = app.run("clip.set_user_timestamp", json!({"source": self.source, "timestamp": position}));
        }
        input.has_focus() || input.lost_focus()
    }
}

fn property(ui: &mut Ui, label: &'static str, value: impl Into<egui::WidgetText>) {
    ui.label(crate::localization::text(label));
    ui.add(egui::Label::new(value).wrap());
    ui.end_row();
}

fn show_production(ui: &mut Ui, metadata: &FieldRecorderMetadata) {
    ui.separator();
    ui.heading(crate::localization::text("Field Recorder Metadata"));
    egui::Grid::new("source_production_metadata").num_columns(2).striped(true).show(ui, |ui| {
        if let Some(scene) = &metadata.scene {
            property(ui, "Scene", scene.as_str());
        }
        if let Some(take) = &metadata.take {
            property(ui, "Take", take.as_str());
        }
        for (index, name) in &metadata.channels {
            ui.label(crate::localized_format!("Channel {index}", index = index));
            ui.add(egui::Label::new(name).wrap());
            ui.end_row();
        }
    });
}
