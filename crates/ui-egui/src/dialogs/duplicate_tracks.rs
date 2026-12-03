use crate::localization::text;
use serde_json::{Value, json};
use soundcraft_model::TrackId;

#[derive(Debug, Clone)]
pub struct DuplicateTracks {
    tracks: Vec<TrackId>,
    count: u32,
    active_playlist: bool,
    alternate_playlists: bool,
    automation: bool,
    inserts: bool,
    sends: bool,
}

impl DuplicateTracks {
    pub(super) fn new(tracks: Vec<TrackId>) -> Self {
        Self { tracks, count: 1, active_playlist: true, alternate_playlists: true, automation: true, inserts: true, sends: true }
    }

    pub(super) fn show(&mut self, ui: &mut egui::Ui, enter: bool) -> Option<Value> {
        ui.horizontal(|ui| {
            let label = ui.label(text("Copies per track"));
            ui.add(egui::DragValue::new(&mut self.count).range(1..=128)).labelled_by(label.id);
        });
        for (checked, label) in [
            (&mut self.active_playlist, "Active playlist"),
            (&mut self.alternate_playlists, "Alternate playlists"),
            (&mut self.automation, "Automation"),
            (&mut self.inserts, "Inserts"),
            (&mut self.sends, "Sends"),
        ] {
            ui.checkbox(checked, text(label));
        }
        super::buttons_enabled(ui, "Duplicate", enter, !self.tracks.is_empty()).then(|| {
            json!({
                "tracks": self.tracks,
                "count": self.count,
                "active_playlist": self.active_playlist,
                "alternate_playlists": self.alternate_playlists,
                "automation": self.automation,
                "inserts": self.inserts,
                "sends": self.sends,
            })
        })
    }
}
