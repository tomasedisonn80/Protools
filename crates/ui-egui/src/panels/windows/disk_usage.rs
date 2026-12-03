use crate::{SoundApp, localization::text};
use soundcraft_engine::io::{RecordingTime, recording_time, sanitize_name};
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Clone, PartialEq)]
struct Targets {
    revision: u64,
    session_file: Option<String>,
    unsaved_dir: PathBuf,
    input_rate: Option<u32>,
}

impl Targets {
    fn current(app: &SoundApp) -> Self {
        let session_file = app.engine.path.clone();
        let unsaved_dir = if session_file.is_some() || cfg!(target_arch = "wasm32") {
            PathBuf::new()
        } else if let Some(root) = &app.autosave_dir {
            root.join(sanitize_name(&app.engine.session().name))
        } else {
            app.fallback_take_dir.clone().unwrap_or_else(std::env::temp_dir)
        };
        let input_rate = app.recorder.as_ref().map(|recorder| recorder.sample_rate);
        Self { revision: app.engine.revision, session_file, unsaved_dir, input_rate }
    }
}

pub(super) fn show(app: &mut SoundApp, ctx: &egui::Context) {
    type Snapshot = (Targets, Arc<RecordingTime>);
    let id = egui::Id::unique("disk-usage-estimate");
    let mut open = app.ui.show_disk_usage;
    super::win(ctx, &mut open, "Disk Usage", egui::vec2(430.0, 215.0), |ui| {
        let session = app.engine.session();
        let bytes: u64 = session.sources.iter().map(|source| source.frames * u64::from(source.channels) * 4).sum();
        ui.label(crate::localized_format!(
            "Session media: {} files, {:.1} MB in memory (32-bit float)",
            session.sources.len(),
            bytes as f64 / 1_048_576.0
        ));
        if let Some(path) = &app.engine.path {
            ui.label(crate::localized_format!("Session file: {path}", path = path));
        }
        ui.separator();
        let refresh = ui
            .horizontal(|ui| {
                ui.strong(text("Available Recording Time"));
                ui.button(text("Refresh")).clicked()
            })
            .inner;
        let targets = Targets::current(app);
        let snapshot = ctx.data_mut(|data| data.get_temp::<Snapshot>(id)).filter(|(previous, _)| previous == &targets);
        let report = match snapshot {
            Some((_, report)) if !refresh => report,
            _ => {
                let report = Arc::new(recording_time(&app.engine, &targets.unsaved_dir, targets.input_rate));
                ctx.data_mut(|data| data.insert_temp(id, (targets, Arc::clone(&report))));
                report
            }
        };
        egui::ScrollArea::vertical().max_height(280.0).show(ui, |ui| show_report(ui, &report));
    });
    if !open {
        ctx.data_mut(|data| data.remove::<Snapshot>(id));
    }
    app.ui.show_disk_usage = open;
}

fn show_report(ui: &mut egui::Ui, report: &RecordingTime) {
    if report.volumes.is_empty() && report.unavailable.is_empty() {
        ui.label(text("No audio tracks are record-enabled."));
        return;
    }
    ui.label(crate::localized_format!("Capture at {} Hz, {}-bit float", report.sample_rate, report.bytes_per_sample * 8));
    for volume in &report.volumes {
        let seconds = volume.seconds;
        let duration = format!("{}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60);
        let mib = volume.available_bytes as f64 / 1_048_576.0;
        ui.label(crate::localized_format!(
            "{duration} available · Armed tracks {tracks} · Channels {channels} · {mib:.1} MiB free",
            duration = duration,
            tracks = volume.tracks,
            channels = volume.channels,
            mib = mib
        ));
        for folder in &volume.folders {
            ui.label(folder.display().to_string());
        }
    }
    for target in &report.unavailable {
        ui.label(crate::localized_format!("Unavailable for {}: {}", target.name, target.error));
    }
}

#[cfg(test)]
mod tests {
    use super::{PathBuf, RecordingTime, show_report};
    use egui_kittest::{Harness, kittest::Queryable};
    use soundcraft_engine::io::RecordingVolume;

    #[test]
    fn disk_usage_shows_each_volume_duration_with_its_track_count() {
        let volume = |folder: &str, tracks, channels, available_bytes, seconds| RecordingVolume {
            folders: vec![PathBuf::from(folder)],
            tracks,
            channels,
            available_bytes,
            seconds,
        };
        let report = RecordingTime {
            sample_rate: 48_000,
            bytes_per_sample: 4,
            volumes: vec![volume("Local Captures", 2, 3, 1_152_000_000, 2_000), volume("Remote Captures", 1, 1, 96_000_000, 500)],
            unavailable: Vec::new(),
        };
        let h = Harness::builder().with_context_setup(crate::framework::install_headless).build_ui(move |ui| show_report(ui, &report));
        h.get_by_label("Capture at 48000 Hz, 32-bit float");
        h.get_by_label_contains("0:33:20 available · Armed tracks 2 · Channels 3");
        h.get_by_label("Local Captures");
        h.get_by_label_contains("0:08:20 available · Armed tracks 1 · Channels 1");
        h.get_by_label("Remote Captures");
    }
}
