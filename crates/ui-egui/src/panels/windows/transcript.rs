use crate::SoundApp;
use egui::{ScrollArea, TextEdit, Ui, vec2};
use serde_json::json;
use soundcraft_engine::transcript::{self, Hit, MAX_PHRASE_WORDS, MAX_TRANSCRIPT_INPUT, MAX_TRANSCRIPT_RESULTS};
use soundcraft_model::{ClipId, Session, TrackId, TrackKind};
use soundcraft_time::{TimeFormat, format_position, to_samples};

#[path = "transcript_speech.rs"]
mod speech;

struct PhraseSpot {
    track: TrackId,
    at: i64,
    count: usize,
    placed: bool,
}

#[derive(Default)]
pub(crate) struct TranscriptWindow {
    pub(crate) open: bool,
    speech: speech::LocalSpeech,
    importing: bool,
    draft: String,
    query: String,
    results: Vec<Hit>,
    revision: Option<u64>,
    selected: Option<(ClipId, usize)>,
    correction: String,
    correction_original: Option<String>,
    spot: Option<PhraseSpot>,
    split_count: Option<u64>,
    error: Option<String>,
}

pub(super) fn show(app: &mut SoundApp, ctx: &egui::Context) {
    if !app.transcript_window.open {
        app.transcript_window.speech.cancel();
        return;
    }
    let mut panel = std::mem::take(&mut app.transcript_window);
    let mut open = true;
    super::win(ctx, &mut open, "Transcript", vec2(540.0, 370.0), |ui| panel.draw(ui, app));
    if !open {
        panel.speech.cancel();
    }
    panel.open = open;
    app.transcript_window = panel;
}

fn auto_controls(ui: &mut Ui, app: &mut SoundApp) {
    if cfg!(target_arch = "wasm32") {
        return;
    }
    let session = app.engine.session();
    let mut selected = session.edit.selected_tracks.iter().copied().filter_map(|id| session.track(id));
    let track = selected.next().filter(|track| track.kind == TrackKind::Audio && selected.next().is_none());
    if let Some(track) = track {
        let id = track.id;
        let mut enabled = transcript::auto_track(session, id);
        let label = crate::localized_format!("Keep {track} transcribed", track = &track.name);
        if ui.add_enabled(app.services.recognize_speech.is_some() || enabled, egui::Checkbox::new(&mut enabled, label)).changed()
            && let Err(error) = app.run("transcript.auto_track", json!({"track":id,"enabled":enabled}))
        {
            app.ui.status = crate::localization::error_text(&error);
        }
    } else {
        ui.label(crate::localization::text("Select one audio track to keep it transcribed."));
    }
    if !app.auto_transcript.status.is_empty() {
        let status = &app.auto_transcript.status;
        let response = ui.label(status);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Status, true, status));
        ui.ctx().accesskit_node_builder(response.id, |node| node.set_live(egui::accesskit::Live::Polite));
    }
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
        auto_controls(ui, app);
        let before_speech = app.engine.revision;
        self.speech.controls(ui, app);
        if app.engine.revision != before_speech {
            self.selected = None;
            self.correction_original = None;
            self.spot = None;
        }
        self.separation_controls(ui, app);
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
            let session = app.engine.session();
            let at = session.edit.selection.start.max(0);
            let destination = session
                .edit
                .selected_tracks
                .iter()
                .copied()
                .find(|id| session.track(*id).is_some_and(|track| track.kind == TrackKind::Audio))
                .or_else(|| self.results.iter().find(|hit| (hit.clip, hit.word) == (clip, word)).map(|hit| hit.track));
            match app.run("transcript.locate", json!({"clip": clip.0, "word": word})) {
                Ok(result) => {
                    self.selected = Some((clip, word));
                    self.correction.clear();
                    self.spot = destination.map(|track| PhraseSpot { track, at, count: 2, placed: false });
                    self.correction_original = self.results.iter().find(|hit| (hit.clip, hit.word) == (clip, word)).map(|hit| hit.text.clone());
                    self.error = None;
                    reveal(app, &result);
                }
                Err(error) => self.error = Some(error),
            }
        }
        if let Some((clip, word)) = self.selected
            && let Some(original) = self.correction_original.as_deref()
            && self.results.iter().any(|hit| (hit.clip, hit.word) == (clip, word) && hit.text == original)
        {
            ui.horizontal(|ui| {
                let label = text("Correct selected transcript word");
                let input = ui.add(TextEdit::singleline(&mut self.correction).hint_text(original).char_limit(256));
                crate::widgets::named_text_field(input, label);
                if ui.add_enabled(!self.correction.trim().is_empty(), egui::Button::new(text("Apply Word Correction"))).clicked() {
                    match app.run("transcript.correct", json!({"clip":clip.0,"word":word,"expected":original,"text":self.correction})) {
                        Ok(_) => {
                            self.selected = None;
                            self.correction.clear();
                            self.error = None;
                        }
                        Err(error) => self.error = Some(error),
                    }
                }
            });
        }
        if let Some((clip, word)) = self.selected
            && let Some(original) = self.correction_original.as_deref()
            && self.results.iter().any(|hit| (hit.clip, hit.word) == (clip, word) && hit.text == original)
            && let Some(spot) = &mut self.spot
            && let Err(error) = draw_spot(spot, ui, app, clip, word)
        {
            self.error = Some(error);
        }
    }

    fn separation_controls(&mut self, ui: &mut Ui, app: &mut SoundApp) {
        let text = crate::localization::text;
        let edit = &app.engine.session().edit;
        let enabled = !edit.selection.is_empty() && !edit.selected_tracks.is_empty();
        ui.horizontal_wrapped(|ui| {
            for (mode, label) in [("sentence", "Split at Sentence Boundaries"), ("speaker", "Split at Speaker Changes")] {
                if ui.add_enabled(enabled, egui::Button::new(text(label))).clicked() {
                    match app.run("transcript.separate", json!({"mode":mode})) {
                        Ok(result) => {
                            self.split_count = result["splits"].as_u64();
                            self.error = None;
                        }
                        Err(error) => {
                            self.split_count = None;
                            self.error = Some(error);
                        }
                    }
                }
            }
        });
        if let Some(count) = self.split_count {
            let label = crate::localized_format!("Transcript splits: {}", count);
            ui.label(&label).widget_info(|| egui::WidgetInfo::labeled(egui::Role::Status, true, &label));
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
        ui.label(text("Paste start and end times in milliseconds relative to the clip, then the word and an optional speaker label. Separate columns with tabs."));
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

fn draw_spot(spot: &mut PhraseSpot, ui: &mut Ui, app: &mut SoundApp, clip: ClipId, word: usize) -> Result<(), String> {
    let text = crate::localization::text;
    let session = app.engine.session();
    let mut altered = false;
    ui.horizontal_wrapped(|ui| {
        let count = ui.label(text("Phrase words"));
        altered |= ui.add(egui::DragValue::new(&mut spot.count).range(1..=MAX_PHRASE_WORDS)).labelled_by(count.id).changed();
        let at = ui.label(text("Spot position in samples"));
        altered |= ui.add(egui::DragValue::new(&mut spot.at).range(0..=soundcraft_time::MAX_POSITION)).labelled_by(at.id).changed();
        let label = text("Destination audio track");
        let old = spot.track;
        egui::ComboBox::from_label(label)
            .selected_text(session.track(spot.track).map_or_else(|| text("Choose a track"), |track| track.name.as_str()))
            .show_ui(ui, |ui| {
                for track in session.tracks.iter().filter(|track| track.kind == TrackKind::Audio) {
                    ui.selectable_value(&mut spot.track, track.id, &track.name);
                }
            })
            .response
            .accessible_name(label);
        altered |= old != spot.track;
    });
    if altered {
        spot.placed = false;
    }
    let phrase = transcript::phrase_text(session, clip, word, spot.count);
    ui.label(phrase.as_deref().unwrap_or_else(|| text("The selected clip does not contain that many consecutive words.")));
    let valid = session.track(spot.track).is_some_and(|track| track.kind == TrackKind::Audio);
    if ui.add_enabled(valid && phrase.is_some(), egui::Button::new(text("Spot Phrase Audio"))).clicked()
        && let Some(expected) = phrase
    {
        spot.placed = false;
        app.run("transcript.spot", json!({"clip":clip.0,"word":word,"count":spot.count,"expected":expected,"track":spot.track,"at":spot.at}))?;
        spot.placed = true;
    }
    if spot.placed {
        let label = text("Phrase audio placed");
        ui.label(label).widget_info(|| egui::WidgetInfo::labeled(egui::Role::Status, true, label));
    }
    Ok(())
}

fn result_label(s: &Session, hit: &Hit) -> String {
    let time = format_position(hit.at, TimeFormat::MinSecs, s.sample_rate, &s.tempo, s.frame_rate, 0, 0);
    let result = format!("{}  ·  {}  ·  {time}", hit.text, hit.clip_name);
    match hit.channel {
        Some(channel) => crate::localized_format!("{result}  ·  Channel {channel}", result = result, channel = channel),
        None => result,
    }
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
    use soundcraft_model::{ChannelFormat, Clip, FileFormat};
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

    #[test]
    fn selected_transcript_result_can_be_corrected_from_its_labelled_editor() {
        let mut s = Session::default();
        let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Speaker"));
        let rate = s.sample_rate.hz();
        let source = soundcraft_engine::io::add_source(
            &mut s,
            "Dialogue",
            craft_audio::AudioBuffer { sample_rate: rate, channels: vec![vec![0.0; 48_000]] },
            None,
            FileFormat::Wav,
        );
        let clip = Clip::audio(s.new_clip_id(), "Cue", source, 0, 0, 24_000);
        soundcraft_engine::edit::place_clip(&mut s, track, clip.clone());
        let mut app = SoundApp::new(soundcraft_engine::Engine::new(s), None, crate::Services::default());
        app.run("transcript.attach", json!({"clip":clip.id.0,"tsv":"10\t24\tMisheard"})).unwrap();
        let original = transcript::search(app.engine.session(), "Misheard").pop().unwrap();
        app.transcript_window.query = original.text.clone();
        app.transcript_window.open = true;
        let mut h = Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(vec2(900.0, 600.0))
            .build_ui_state(|ui, app| show(app, ui.ctx()), app);
        h.run_steps(3);
        let label = result_label(h.state().engine.session(), &original);
        h.get_by_label(&label).click_accesskit();
        h.run_steps(3);
        h.get_by_label("Correct selected transcript word").focus();
        h.run_steps(2);
        h.event(egui::Event::Text("Corrected".into()));
        h.run_steps(2);
        h.get_by_label("Apply Word Correction").click_accesskit();
        h.run_steps(3);
        let s = h.state().engine.session();
        assert!(transcript::search(s, "Misheard").is_empty());
        let matches = transcript::search(s, "Corrected");
        assert_eq!(matches[0].at, original.at);
        assert_eq!(s.find_clip(clip.id).unwrap().1, &clip);
    }

    #[test]
    fn spotting_a_two_word_phrase_places_only_its_original_source_range_at_the_edit_position() {
        let mut s = Session::default();
        let source_track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Reader"));
        let destination = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Dialogue edit"));
        let source = soundcraft_engine::io::add_source(
            &mut s,
            "Original recording",
            craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.25; 48_000]] },
            None,
            FileFormat::Wav,
        );
        let original = Clip::audio(s.new_clip_id(), "Take", source, 960, 12_000, 24_000);
        soundcraft_engine::edit::place_clip(&mut s, source_track, original.clone());
        let mut app = SoundApp::new(soundcraft_engine::Engine::new(s), None, crate::Services::default());
        app.run("transcript.attach", json!({"clip":original.id.0,"tsv":"10\t20\tblue\n25\t40\tsky\n50\t80\tagain"})).unwrap();
        app.run("edit.select", json!({"tracks":[destination.0],"start":72000,"exact":true})).unwrap();
        app.transcript_window.open = true;
        app.transcript_window.query = "blue".into();
        let mut h = Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(vec2(1000.0, 700.0))
            .build_ui_state(|ui, app| show(app, ui.ctx()), app);
        h.run_steps(3);
        let s = h.state().engine.session();
        let label = result_label(s, &transcript::search(s, "blue")[0]);
        h.get_by_label(&label).click_accesskit();
        h.run_steps(3);
        h.get_by_label("blue sky");
        h.get_by_label("Spot Phrase Audio").click_accesskit();
        h.run_steps(3);
        h.get_by_label("Phrase audio placed");
        {
            let s = h.state().engine.session();
            let destination = s.track(destination).unwrap();
            assert_eq!(destination.clips().len(), 1);
            let placed = &destination.clips()[0];
            assert_ne!(placed.id, original.id);
            assert_eq!(placed.source(), Some(source));
            assert_eq!((placed.source_offset(), placed.start, placed.length), (1440, 72000, 1440));
            assert_eq!(s.find_clip(original.id).unwrap().1, &original);
            assert_eq!(s.sources.len(), 1);
        }
        // A repeated click cannot overwrite the clip just placed.
        assert!(
            h.state_mut()
                .run(
                    "transcript.spot",
                    json!({
                        "clip":original.id.0,"word":0,"count":2,"expected":"blue sky","track":destination.0,"at":72000
                    })
                )
                .is_err()
        );
        h.state_mut().run("edit.undo", json!({})).unwrap();
        assert!(h.state().engine.session().track(destination).unwrap().clips().is_empty());
    }

    #[test]
    fn transcript_separation_buttons_split_only_eligible_clips_in_the_edit_range_and_undo_together() {
        let mut s = Session::default();
        let first = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("First reader"));
        let second = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Second reader"));
        let audio = || craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.1; 48_000]] };
        let source = soundcraft_engine::io::add_source(&mut s, "Dialogue", audio(), None, FileFormat::Wav);
        let other = soundcraft_engine::io::add_source(&mut s, "Untranscribed", audio(), None, FileFormat::Wav);
        let a = Clip::audio(s.new_clip_id(), "First", source, 0, 0, 10_000);
        let b = Clip::audio(s.new_clip_id(), "Second", source, 0, 12_000, 10_000);
        let untranscribed = Clip::audio(s.new_clip_id(), "Room tone", other, 0, 800, 9000);
        let mut locked = Clip::audio(s.new_clip_id(), "Locked", source, 0, 11_000, 10_000);
        locked.edit_locked = true;
        s.track_mut(first).unwrap().playlist_mut().unwrap().clips = vec![a.clone(), untranscribed.clone()];
        s.track_mut(second).unwrap().playlist_mut().unwrap().clips = vec![locked.clone(), b.clone()];
        let mut app = SoundApp::new(soundcraft_engine::Engine::new(s), None, crate::Services::default());
        app.run(
            "transcript.attach",
            json!({
                "clip":a.id.0,"tsv":"10\t18\tOne.\tA\n30\t45\tTwo\tA\n60\t68\tthree!\tB\n90\t100\tFour\tB\n130\t145\tfive\tA"
            }),
        )
        .unwrap();
        // The first sentence onset is outside the selection for A but inside for B, while
        // the last speaker transition is outside the selection for B but inside for A.
        app.run("edit.select", json!({"tracks":[first.0,second.0],"start":2000,"end":16600,"exact":true})).unwrap();
        let before = app.engine.session().tracks.clone();
        app.transcript_window.open = true;
        let mut h = Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(vec2(1000.0, 700.0))
            .build_ui_state(|ui, app| show(app, ui.ctx()), app);
        h.run_steps(3);
        for (button, expected_a, expected_b) in [
            ("Split at Sentence Boundaries", vec![0, 4320], vec![12000, 13440, 16320]),
            ("Split at Speaker Changes", vec![0, 2880, 6240], vec![12000, 14880]),
        ] {
            h.get_by_label(button).click_accesskit();
            h.run_steps(3);
            h.get_by_label("Transcript splits: 3");
            let s = h.state().engine.session();
            let starts = |track| {
                s.track(track)
                    .unwrap()
                    .clips()
                    .iter()
                    .filter(|clip| clip.source() == Some(source) && !clip.edit_locked)
                    .map(|clip| clip.start)
                    .collect::<Vec<_>>()
            };
            assert_eq!(starts(first), expected_a);
            assert_eq!(starts(second), expected_b);
            assert_eq!(s.find_clip(untranscribed.id).unwrap().1, &untranscribed);
            assert_eq!(s.find_clip(locked.id).unwrap().1, &locked);
            assert_eq!(s.sources.len(), 2);
            h.state_mut().run("edit.undo", json!({})).unwrap();
            assert_eq!(h.state().engine.session().tracks, before);
            h.run_steps(3);
        }
    }
}
