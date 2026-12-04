use crate::SoundApp;
use egui::{ScrollArea, TextEdit, Ui, vec2};
use serde_json::json;
use soundcraft_engine::transcript::{self, Hit, MAX_TRANSCRIPT_INPUT, MAX_TRANSCRIPT_RESULTS};
use soundcraft_model::{ClipId, Session};
use soundcraft_time::{TimeFormat, format_position, to_samples};

#[derive(Default)]
pub(crate) struct TranscriptWindow {
    pub(crate) open: bool,
    importing: bool,
    draft: String,
    query: String,
    results: Vec<Hit>,
    revision: Option<u64>,
    selected: Option<(ClipId, usize)>,
    error: Option<String>,
}

pub(super) fn show(app: &mut SoundApp, ctx: &egui::Context) {
    if !app.transcript_window.open {
        return;
    }
    let mut panel = std::mem::take(&mut app.transcript_window);
    let mut open = true;
    super::win(ctx, &mut open, "Transcript", vec2(540.0, 370.0), |ui| panel.draw(ui, app));
    panel.open = open;
    app.transcript_window = panel;
}

impl TranscriptWindow {
    fn draw(&mut self, ui: &mut Ui, app: &mut SoundApp) {
        let text = crate::localization::text;
        let mut changed = false;
        ui.horizontal(|ui| {
            let search = ui.add(TextEdit::singleline(&mut self.query).hint_text(text("Search Transcript")).char_limit(256));
            changed = crate::widgets::named_text_field(search, text("Search Transcript")).changed();
            if ui.toggle_value(&mut self.importing, text("Import Timed Text")).changed() {
                self.error = None;
            }
        });
        if self.importing {
            self.import(ui, app);
        }
        if let Some(error) = &self.error {
            ui.label(crate::localization::error_text(error));
        }

        if changed || self.revision != Some(app.engine.revision) {
            self.results = transcript::search(app.engine.session(), &self.query);
            self.revision = Some(app.engine.revision);
        }
        if self.results.is_empty() {
            if !self.query.trim().is_empty() {
                ui.label(text("No transcript matches"));
            }
            return;
        }
        if self.results.len() == MAX_TRANSCRIPT_RESULTS {
            ui.label(text("Showing the first 500 results"));
        }
        let mut pressed = None;
        let row_height = ui.spacing().interact_size.y;
        ScrollArea::vertical().id_salt("transcript-results").max_height(240.0).show_rows(ui, row_height, self.results.len(), |ui, range| {
            for hit in &self.results[range] {
                let word = (hit.clip, hit.word);
                if ui.selectable_label(self.selected == Some(word), result_label(app.engine.session(), hit)).clicked() {
                    pressed = Some(word);
                }
            }
        });
        if let Some((clip, word)) = pressed {
            match app.run("transcript.locate", json!({"clip": clip.0, "word": word})) {
                Ok(result) => {
                    self.selected = Some((clip, word));
                    self.error = None;
                    reveal(app, &result);
                }
                Err(error) => self.error = Some(error),
            }
        }
    }

    fn import(&mut self, ui: &mut Ui, app: &mut SoundApp) {
        let text = crate::localization::text;
        let selected = transcript::import_target(app.engine.session());
        if let Some((_, clip)) = selected.and_then(|id| app.engine.session().find_clip(id)) {
            ui.label(crate::localized_format!("Timed text for {}", clip.name));
        } else {
            ui.label(text("Select one audio clip to attach timed text."));
        }
        ui.label(text("Paste start and end times in milliseconds relative to the clip, then the word. Separate columns with tabs."));
        let content =
            TextEdit::multiline(&mut self.draft).desired_rows(4).desired_width(f32::INFINITY).char_limit(MAX_TRANSCRIPT_INPUT).lock_focus(true);
        crate::widgets::named_text_field(ui.add(content), text("Timed transcript"));
        let ready = selected.is_some() && !self.draft.trim().is_empty();
        if ui.add_enabled(ready, egui::Button::new(text("Attach"))).clicked()
            && let Some(clip) = selected
        {
            match app.run("transcript.attach", json!({"clip": clip.0, "tsv": self.draft})) {
                Ok(_) => {
                    self.importing = false;
                    self.draft.clear();
                    self.error = None;
                    self.selected = None;
                }
                Err(error) => self.error = Some(error),
            }
        }
    }
}

fn result_label(s: &Session, hit: &Hit) -> String {
    let time = format_position(hit.at, TimeFormat::MinSecs, s.sample_rate, &s.tempo, s.frame_rate, 0, 0);
    format!("{}  ·  {}  ·  {time}", hit.text, hit.clip_name)
}

fn reveal(app: &mut SoundApp, result: &serde_json::Value) {
    if let Some(track) = result["track"].as_u64() {
        app.edit_scroll_into_view = Some(soundcraft_model::TrackId(track));
    }
    let Some(at) = result["at"].as_i64() else { return };
    let s = app.engine.session();
    let [left, _, right, _] = app.edit_layout.timeline;
    let visible = to_samples(f64::from((right - left).max(0.0)) * s.edit.zoom.samples_per_px.max(0.01));
    let first = s.edit.zoom.scroll;
    if at < first || at >= first.saturating_add(visible) {
        let _ = app.run("view.scroll", json!({"to": at.saturating_sub(visible / 2).max(0)}));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable};
    use soundcraft_model::{ChannelFormat, Clip, FileFormat, TrackKind};
    use soundcraft_time::Range;

    #[test]
    fn repeated_transcript_search_goes_to_the_second_word_after_moving_its_clip() {
        let mut s = Session::default();
        let rate = s.sample_rate.hz();
        let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Dialogue"));
        let samples: Vec<_> = (0..60_000).map(|i| (i as f32 * 0.03).sin() * 0.2).collect();
        let source = soundcraft_engine::io::add_source(
            &mut s,
            "Original cue audio",
            craft_audio::AudioBuffer { sample_rate: rate, channels: vec![samples.clone()] },
            None,
            FileFormat::Wav,
        );
        let clip = Clip::audio(s.new_clip_id(), "Line read", source, 4_800, 24_000, 48_000);
        let clip_id = clip.id;
        soundcraft_engine::edit::place_clip(&mut s, track, clip.clone());
        s.edit.link_timeline_edit = false;
        s.edit.timeline_selection = Range::new(1_000, 2_000);
        let mut app = SoundApp::new(soundcraft_engine::Engine::new(s), None, crate::Services::default());
        app.run("edit.select", json!({"clips": [clip_id.0]})).unwrap();
        crate::menus::invoke_menu(&mut app, "window.transcript", "Window > Transcript");
        let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(vec2(1400.0, 900.0)).build_ui_state(
            |ui, app| {
                let ctx = ui.ctx().clone();
                app.logic(&ctx);
                app.ui(ui);
            },
            app,
        );
        h.run_steps(5);
        h.get_by_label("Import Timed Text").hover();
        h.run_steps(2);
        h.get_by_label("Import Timed Text").click();
        h.run_steps(3);
        h.get_by_label("Timed transcript").focus();
        h.run_steps(2);
        h.event(egui::Event::Paste("100\t190\tEcho\n350\t500\tagain\n800\t920\techo".into()));
        h.run_steps(2);
        h.get_by_label("Attach").hover();
        h.run_steps(2);
        h.get_by_label("Attach").click();
        h.run_steps(2);
        assert!(h.state().engine.is_dirty());
        assert_eq!(h.state().engine.session().find_clip(clip_id).unwrap().1, &clip);

        h.get_by_label("Search Transcript").focus();
        h.run_steps(2);
        h.event(egui::Event::Text("ECHO".into()));
        h.run_steps(2);
        let first = transcript::search(h.state().engine.session(), "echo");
        assert_eq!(first.iter().map(|hit| hit.at).collect::<Vec<_>>(), [28_800, 62_400]);
        h.state_mut().run("edit.move_clips", json!({"clips": [clip_id.0], "by": 12_000})).unwrap();
        h.run_steps(2);
        let s = h.state().engine.session();
        let matches = transcript::search(s, "echo");
        assert_eq!(matches.iter().map(|hit| hit.at).collect::<Vec<_>>(), [40_800, 74_400]);
        let label = result_label(s, &matches[1]);
        let before_navigation = h.state().engine.session_arc();
        let history = h.state().engine.undo_history().len();
        h.get_by_label(&label).hover();
        h.run_steps(2);
        h.get_by_label(&label).click();
        h.run_steps(2);

        let s = h.state().engine.session();
        assert_eq!(s.edit.selection, Range::point(74_400));
        assert_eq!(s.edit.timeline_selection, Range::new(1_000, 2_000));
        assert_eq!(s.edit.selected_tracks, [track]);
        assert_eq!(s.tracks, before_navigation.tracks);
        assert_eq!(s.pool.get(source).unwrap().buffer.channels[0], samples);
        assert_eq!(h.state().engine.undo_history().len(), history);

        let (bundle, _) = soundcraft_engine::io::session_bundle(s).unwrap();
        let mut reopened = soundcraft_engine::Engine::default();
        soundcraft_engine::io::open_session_bytes(&mut reopened, "Transcript.scraftz", &bundle).unwrap();
        assert_eq!(transcript::search(reopened.session(), "echo"), matches);
    }
}
