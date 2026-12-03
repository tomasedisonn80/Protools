use crate::{SoundApp, localization::text};
use serde_json::{Value, json};
use soundcraft_model::TrackId;
use std::collections::HashSet;

#[derive(Debug, Clone, Default)]
pub struct MatchDraft {
    review: Option<Review>,
}

#[derive(Debug, Clone, serde::Deserialize)]
struct Review {
    #[serde(skip)]
    path: String,
    matches: Vec<MatchRow>,
}

#[derive(Debug, Clone, serde::Deserialize)]
struct MatchRow {
    source: TrackId,
    name: String,
    status: MatchStatus,
    candidates: Vec<Candidate>,
    #[serde(skip)]
    selected: Option<TrackId>,
}

#[derive(Debug, Clone, serde::Deserialize)]
struct Candidate {
    id: TrackId,
    name: String,
}

#[derive(Debug, Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
enum MatchStatus {
    Exact,
    Approximate,
    Ambiguous,
    Unmatched,
}

impl MatchStatus {
    fn label(self) -> &'static str {
        match self {
            Self::Exact => "Exact name",
            Self::Approximate => "Case-insensitive name",
            Self::Ambiguous => "Multiple matches",
            Self::Unmatched => "No match",
        }
    }
}

pub(super) fn show(app: &mut SoundApp, ui: &mut egui::Ui, path: &mut String, draft: &mut MatchDraft, enter: bool) -> Option<(String, Value)> {
    if draft.review.as_ref().is_some_and(|review| review.path != *path) {
        draft.review = None;
    }
    let Some(review) = &mut draft.review else {
        let (_, params) = super::path_prompt_form(app, ui, "file.import_session_data", path, "path", enter)?;
        if let Ok(result) = app.run("file.session_import_matches", params) {
            match serde_json::from_value::<Review>(result) {
                Ok(mut review) => {
                    review.path.clone_from(path);
                    for row in &mut review.matches {
                        if let [candidate] = row.candidates.as_slice() {
                            row.selected = Some(candidate.id);
                        }
                    }
                    draft.review = Some(review);
                }
                Err(error) => app.ui.status = crate::localization::error_text(&error.to_string()),
            }
        }
        return None;
    };
    ui.label(&review.path);
    if ui.button(text("Choose another session…")).clicked() {
        draft.review = None;
        return None;
    }
    match_rows(ui, &mut review.matches);
    let mut destinations = HashSet::new();
    let duplicate = review.matches.iter().filter_map(|row| row.selected).any(|id| !destinations.insert(id));
    if duplicate {
        ui.label(text("Choose a different destination for each imported track."));
    }
    ui.label(text("Import replaces playlists on the approved destination tracks."));
    if super::buttons_enabled(ui, "Import", enter, !destinations.is_empty() && !duplicate) {
        let bindings: Vec<_> = review.matches.iter().filter_map(|row| Some(json!({"source": row.source, "destination": row.selected?}))).collect();
        return Some(("file.import_session_data".to_owned(), json!({"path": review.path, "track_map": bindings})));
    }
    None
}

fn match_rows(ui: &mut egui::Ui, rows: &mut [MatchRow]) {
    egui::ScrollArea::vertical().id_salt("session_match_rows").max_height(260.0).show(ui, |ui| {
        egui::Grid::new("session_match_grid").striped(true).show(ui, |ui| {
            ui.strong(text("Donor track"));
            ui.strong(text("Name match"));
            ui.strong(text("Destination track"));
            ui.end_row();
            for row in rows {
                ui.label(&row.name);
                ui.label(text(row.status.label()));
                let chosen = row.candidates.iter().find(|candidate| Some(candidate.id) == row.selected).map(|candidate| candidate.name.as_str());
                ui.add_enabled_ui(!row.candidates.is_empty(), |ui| {
                    egui::ComboBox::from_id_salt(("session_match_destination", row.source.0))
                        .selected_text(chosen.unwrap_or_else(|| text("Skip")))
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut row.selected, None, text("Skip"));
                            for candidate in &row.candidates {
                                ui.selectable_value(&mut row.selected, Some(candidate.id), &candidate.name);
                            }
                        });
                });
                ui.end_row();
            }
        });
    });
}
