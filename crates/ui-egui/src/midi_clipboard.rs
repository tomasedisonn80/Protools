//! Standard MIDI Files carried as audio/midi data URLs through the desktop text clipboard.
use crate::{SoundApp, localization::text};
use craft_mime::base64::STANDARD;
use serde_json::json;
use soundcraft_model::TrackId;
use soundcraft_time::Samples;
use web_time::Instant;

const PREFIX: &str = "data:audio/midi;base64,";
const MAX_BYTES: usize = 1024 * 1024;

pub(crate) struct Paste {
    track: TrackId,
    at: Samples,
    started: Instant,
}

pub(crate) fn menu(app: &mut SoundApp, ui: &mut egui::Ui) {
    ui.menu_button(text("MIDI Clipboard"), |ui| {
        // Scripted menu clicks carry no system clipboard authority.
        let clipboard_available = app.synthetic_batch.is_none();
        let edit = &app.engine.session().edit;
        let can_copy = !edit.selected_clips.is_empty() || !edit.selection.is_empty();
        if ui.add_enabled(clipboard_available && can_copy, egui::Button::new(text("Copy MIDI Passage"))).clicked() {
            copy(app, ui.ctx());
            ui.close();
        }
        let session = app.engine.session();
        let target = match session.edit.selected_tracks.as_slice() {
            [track] if session.track(*track).is_some_and(|track| track.kind.is_midi()) => Some(*track),
            _ => None,
        };
        if ui.add_enabled(clipboard_available && target.is_some(), egui::Button::new(text("Paste MIDI Passage"))).clicked()
            && let Some(track) = target
        {
            app.midi_clipboard = Some(Paste { track, at: session.edit.selection.start, started: Instant::now() });
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::RequestPaste);
            ui.close();
        }
    });
}

fn copy(app: &mut SoundApp, ctx: &egui::Context) {
    match soundcraft_engine::io::copy_midi_passage(&app.engine) {
        Ok(bytes) if bytes.len() <= MAX_BYTES => {
            ctx.copy_text(format!("{PREFIX}{}", STANDARD.encode(&bytes)));
            app.ui.status = text("MIDI passage copied to the system clipboard").into();
        }
        Ok(_) => app.ui.status = text("MIDI clipboard contents exceed the size limit").into(),
        Err(error) => app.ui.status = error.to_string(),
    }
}

/// Read the clipboard response from the host before egui routes it to a focused widget.
pub(crate) fn receive(app: &mut SoundApp, events: &mut Vec<egui::Event>) {
    let Some(request) = app.midi_clipboard.take() else { return };
    if request.started.elapsed().as_secs() >= 2 {
        return;
    }
    let paste = events.iter().position(|event| matches!(event, egui::Event::Paste(_))).map(|index| events.remove(index));
    let Some(egui::Event::Paste(paste)) = paste else {
        app.midi_clipboard = Some(request);
        return;
    };
    let data = paste
        .trim()
        .strip_prefix(PREFIX)
        .filter(|encoded| encoded.len() <= MAX_BYTES.div_ceil(3) * 4)
        .and_then(|encoded| STANDARD.decode(encoded).ok());
    let Some(bytes) = data else {
        app.ui.status = text("The clipboard does not contain a MIDI data URL").into();
        return;
    };
    if app.run("midi.paste_passage", json!({"track": request.track, "at": request.at, "bytes": bytes})).is_ok() {
        app.ui.status = text("MIDI passage pasted from the system clipboard").into();
    }
}
