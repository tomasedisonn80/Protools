use crate::{WorkspaceAssetRatings, localization::text};
use soundcraft_engine::{file_access, io::is_workspace_media};
use std::borrow::Cow;
use std::path::Path;

impl WorkspaceAssetRatings {
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(super) fn row_label<'a>(&self, name: impl Into<Cow<'a, str>>, path: &Path) -> Cow<'a, str> {
        let name = name.into();
        if let Some(rating) = rating_path(path).and_then(|path| self.get(&path)) {
            let rating = stars(rating);
            return crate::localized_format!("{name} · {rating}", name = name, rating = rating).into();
        }
        name
    }

    pub(super) fn control(&mut self, ui: &mut egui::Ui, selected: Option<&Path>) {
        let Some(path) = selected
            .filter(|path| is_workspace_media(path) && file_access::check_read(path).is_ok() && path.is_file())
            .and_then(rating_path)
            .filter(|path| path.to_str().is_some())
        else {
            return;
        };
        let original = self.get(&path).unwrap_or(0);
        let mut rating = original;
        let menu = ui.menu_button(text("File Rating"), |ui| {
            for score in 0..=5 {
                if ui.radio_value(&mut rating, score, stars(score)).clicked() {
                    ui.close();
                }
            }
        });
        menu.response.on_hover_text(stars(original));
        if rating != original {
            if rating == 0 {
                self.0.remove(path.as_ref());
            } else {
                self.0.insert(path.into_owned(), rating);
            }
            ui.ctx().request_repaint();
        }
    }

    fn get(&self, path: &Path) -> Option<u8> {
        self.0.get(path).copied().filter(|rating| (1..=5).contains(rating))
    }
}

fn rating_path(path: &Path) -> Option<Cow<'_, Path>> {
    if path.is_absolute() {
        return Some(Cow::Borrowed(path));
    }
    std::path::absolute(path).ok().map(Cow::Owned)
}

fn stars(rating: u8) -> Cow<'static, str> {
    match rating {
        0 => text("Unrated").into(),
        1 => text("1 star").into(),
        _ => crate::localized_format!("{} stars", rating).into(),
    }
}
