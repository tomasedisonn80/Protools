//! Close commands for app-owned floating tools, using their actual egui stacking order.

use crate::SoundApp;
use egui::Id;
use soundcraft_model::TrackId;

enum Tool<'a> {
    Flag(&'a mut bool),
    Preferences,
    Audiosuite,
    Output(TrackId),
    Send(TrackId, usize),
    Plugin(TrackId, usize),
}

pub(super) fn close_foreground(app: &mut SoundApp) {
    if app.dialogs.open.is_some() {
        return;
    }
    let ui = &mut app.ui;
    let mut tools: Vec<_> = [
        ("About SoundCraft", &mut ui.show_about),
        ("Session Info", &mut ui.show_session_info),
        ("Session Audio Health", &mut ui.show_audio_health),
        ("Loudness Meter", &mut ui.show_loudness),
        ("Automation", &mut ui.show_automation),
        ("Transport", &mut ui.show_transport),
        ("Big Counter", &mut ui.show_big_counter),
        ("System Usage", &mut ui.show_system_usage),
        ("Task Manager", &mut ui.show_task_manager),
        ("Metadata Inspector", &mut ui.show_metadata),
        ("MIDI Event List", &mut ui.show_event_list),
        ("MIDI Keyboard", &mut ui.show_midi_keyboard),
        ("Workspace", &mut ui.show_workspace),
        ("Window Configurations", &mut ui.show_configurations),
        ("Playback Engine", &mut ui.show_playback_engine),
        ("I/O Setup", &mut ui.show_io_setup),
        ("Keyboard Shortcuts", &mut ui.show_shortcuts),
        ("Clip Effects", &mut ui.show_clip_effects),
        ("Video", &mut ui.show_video),
        ("Video Universe", &mut ui.show_video_universe),
    ]
    .into_iter()
    .filter(|(_, open)| **open)
    .map(|(name, open)| (Id::unique(name), Tool::Flag(open)))
    .collect();
    if app.stem_window.open {
        tools.push((Id::unique("stem_separator"), Tool::Flag(&mut app.stem_window.open)));
    }
    let doc = app.doc_epoch;
    tools.extend(ui.output_windows.iter().map(|&track| (crate::mix_window::output_window_id(doc, track), Tool::Output(track))));
    tools.extend(ui.send_windows.iter().map(|&(track, slot)| (crate::mix_window::send_window_id(doc, track, slot), Tool::Send(track, slot))));
    tools.extend(ui.plugin_windows.iter().map(|&(track, slot)| {
        let id = app.plugin_window_ids.get(&(track, slot)).copied().unwrap_or_else(|| crate::panels::plugin_window_id(track, slot));
        (id, Tool::Plugin(track, slot))
    }));
    if ui.show_preferences {
        tools.push((Id::unique("preferences_window"), Tool::Preferences));
    }
    if ui.audiosuite.is_some() {
        tools.push((crate::dialogs::audiosuite_window_id(), Tool::Audiosuite));
    }

    let top = app
        .docking_context
        .as_ref()
        .and_then(|ctx| ctx.memory(|memory| memory.layer_ids().filter_map(|layer| tools.iter().position(|(id, _)| *id == layer.id)).last()));
    let Some(top) = top.or_else(|| (tools.len() == 1).then_some(0)) else { return };
    match tools.swap_remove(top).1 {
        Tool::Flag(open) => *open = false,
        Tool::Preferences => {
            ui.show_preferences = false;
            app.preferences.discard_draft();
        }
        Tool::Audiosuite => {
            ui.audiosuite = None;
            if let Some(player) = &app.player {
                player.stop_offline_preview();
            }
        }
        Tool::Output(track) => ui.output_windows.retain(|&id| id != track),
        Tool::Send(track, slot) => ui.send_windows.retain(|&(id, index)| (id, index) != (track, slot)),
        Tool::Plugin(track, slot) => ui.plugin_windows.retain(|&(id, index)| (id, index) != (track, slot)),
    }
}
