use serde_json::{Value, json};
use soundcraft_engine::session_metadata::SessionCredits;
use soundcraft_model::Session;

#[derive(Debug, Clone)]
pub struct CreditsDraft {
    title: String,
    artists: String,
    contributors: String,
    recording_location: String,
    comments: String,
}

impl CreditsDraft {
    pub(crate) fn new(session: &Session) -> Self {
        let credits = SessionCredits::from_session(session);
        Self {
            title: credits.title,
            artists: credits.artists.join("\n"),
            contributors: credits.contributors.join("\n"),
            recording_location: credits.recording_location,
            comments: session.comments.clone(),
        }
    }

    pub(super) fn form(&mut self, ui: &mut egui::Ui) -> Option<Value> {
        for (label, value, rows) in [
            ("Session title", &mut self.title, 1),
            ("Artists (one per line)", &mut self.artists, 2),
            ("Contributors (one per line)", &mut self.contributors, 2),
            ("Recording location", &mut self.recording_location, 1),
            ("Session comments", &mut self.comments, 3),
        ] {
            let label = crate::localization::text(label);
            ui.label(label);
            let editor = if rows == 1 { egui::TextEdit::singleline(value) } else { egui::TextEdit::multiline(value).desired_rows(rows) };
            crate::widgets::named_text_field(ui.add(editor.desired_width(350.0)), label);
        }
        fn names(value: &str) -> Vec<&str> {
            value.lines().map(str::trim).filter(|name| !name.is_empty()).collect()
        }
        // Enter belongs to the multiline fields. The Apply button takes keyboard focus normally.
        super::buttons(ui, "Apply", false).then(|| {
            json!({
                "title": self.title,
                "artists": names(&self.artists),
                "contributors": names(&self.contributors),
                "recording_location": self.recording_location,
                "comments": self.comments,
            })
        })
    }
}
