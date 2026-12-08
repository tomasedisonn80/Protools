//! The menu bar, built from the incumbent's menu catalog so every item has its place. Items
//! that map to a command are live; the rest are shown disabled (and listed in the parity report).
//! A few features we do not have yet keep their catalog place as placeholders
//! ([`catalog::PLACEHOLDERS`]): they are never interactive and say so on hover, as the Preferences
//! placeholders do.

use crate::{MainWindow, SoundApp};
use serde_json::{Value, json};
use soundcraft_engine::catalog;

mod floating;

/// UI-layer commands: (id, label, catalog path or "", shortcut).
pub const UI_COMMANDS: &[(&str, &str, &str, Option<&str>)] = &[
    ("session.open_safe_mode", "Open in Safe Mode…", "File > Open in Safe Mode…", None),
    ("session.cloud_backup_enable", "Enable Cloud Backup…", "File > Cloud Backup > Enable", None),
    ("session.cloud_backup_disable", "Disable Cloud Backup…", "File > Cloud Backup > Disable", None),
    ("session.save_copy_sketch", "Save Session Copy with Sketch…", "File > Save Session Copy with Sketch…", None),
    #[cfg(not(target_arch = "wasm32"))]
    ("ui.transport_lead", "Lead Transport", "", None),
    #[cfg(not(target_arch = "wasm32"))]
    ("ui.transport_follow", "Follow Transport", "", None),
    #[cfg(not(target_arch = "wasm32"))]
    ("ui.transport_unlink", "Unlink Transport", "", None),
    #[cfg(not(target_arch = "wasm32"))]
    ("ui.transport_link_status", "Transport Link Status", "", None),
    ("app.checkForUpdates", "Check for Updates…", "", None),
    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    (crate::ara_editor::COMMAND, "Integrated Audio Editor", "", None),
    (crate::video_track::PROCESSING_COMMAND, "Enable GPU Processing", "", None),
    ("ui.preset_cycle_start", "Audition Presets", "", None),
    ("ui.preset_cycle_use", "Use Auditioned Preset", "", None),
    ("ui.preset_cycle_cancel", "Cancel Preset Audition", "", None),
    ("ui.offline_preset_save", "Save Offline Processor Preset", "", None),
    ("ui.offline_preset_load", "Load Offline Processor Preset", "", None),
    ("ui.dock", "Arrange Panel", "", None),
    ("ui.dock.reset", "Reset Panel Layout", "Window > Reset Panel Layout", None),
    (crate::edit_window::TRACK_REGION_FOCUS_COMMAND, "Switch Track Region Focus", "", None),
    ("window.mix", "Mix", "Window > Mix", Some("Cmd+=")),
    ("window.edit", "Edit", "Window > Edit", Some("Cmd+=")),
    ("window.toggle_mix_edit", "Toggle Mix/Edit", "", Some("Cmd+=")),
    ("window.mix_separate", "Mix in Separate Window", "", None),
    ("window.transport", "Transport", "Window > Transport", Some("Cmd+1")),
    #[cfg(not(target_arch = "wasm32"))]
    ("video.external_output", "External Picture Output", "", None),
    #[cfg(not(target_arch = "wasm32"))]
    ("setup.network_surface", "Network Control Surface", "", None),
    #[cfg(not(target_arch = "wasm32"))]
    ("window.tempo_sync", "Tempo Sync", "Setup > MIDI > Tempo Sync", None),
    #[cfg(not(target_arch = "wasm32"))]
    ("setup.tempo_sync", "Tempo Sync", "", None),
    #[cfg(target_os = "linux")]
    ("setup.sample_clock_device", "Hardware Sample Clock", "", None),
    ("window.stem_separator", "Stem Separator", "Window > Stem Separator", None),
    ("window.big_counter", "Big Counter", "Window > Big Counter", Some("Cmd+3")),
    ("window.memory_locations", "Memory Locations", "Window > Memory Locations", Some("Cmd+5")),
    ("window.undo_history", "Undo History", "Window > Undo History", None),
    ("window.clip_list", "Clip List", "Window > Clip List", None),
    ("window.track_list", "Track List", "View > Other Displays > Track List", None),
    ("window.clip_list_view", "Clip List", "View > Other Displays > Clip List", None),
    ("window.narrow_mix", "Narrow Mix", "View > Narrow Mix", Some("Cmd+Alt+M")),
    ("view.zoom_once", "Zoom Once", "View > Zoom Once", Some("Shift+F5")),
    ("window.session_info", "Session Info", "", None),
    ("window.audio_health", "Session Audio Health", "", None),
    ("window.loudness", "Loudness Meter", "", None),
    ("meter.loudness", "Read Loudness", "", None),
    ("meter.loudness_history", "Read Loudness History", "", None),
    ("meter.loudness_reset", "Reset Loudness", "", None),
    ("window.about", "About SoundCraft", "", None),
    ("window.close", "Close Window", "Window > Close Window", Some("Cmd+W")),
    ("window.hide_floating", "Hide All Floating Windows", "Window > Hide All Floating Windows", Some("Cmd+Ctrl+W")),
    ("window.midi_editor", "MIDI Editor", "Window > MIDI Editor", None),
    ("window.midi_editor_second", "New MIDI Editor", "Window > New MIDI Editor", None),
    ("window.midi_target_primary", "Target First MIDI Editor", "", None),
    ("window.midi_target_second", "Target Second MIDI Editor", "", None),
    ("transport.shuttle_first_two", "Shuttle First Two Selected Tracks", "", None),
    ("transport.shuttle_forward_half", "Shuttle First Two Selected Tracks Forward at 0.5x", "", Some("Cmd+Alt+6")),
    ("transport.shuttle_forward_normal", "Shuttle First Two Selected Tracks Forward at 1x", "", Some("Cmd+Alt+7")),
    ("transport.shuttle_forward_double", "Shuttle First Two Selected Tracks Forward at 2x", "", Some("Cmd+Alt+8")),
    ("transport.shuttle_reverse_half", "Shuttle First Two Selected Tracks Backward at 0.5x", "", Some("Cmd+Alt+Shift+6")),
    ("transport.shuttle_reverse_normal", "Shuttle First Two Selected Tracks Backward at 1x", "", Some("Cmd+Alt+Shift+7")),
    ("transport.shuttle_reverse_double", "Shuttle First Two Selected Tracks Backward at 2x", "", Some("Cmd+Alt+Shift+8")),
    ("window.universe", "Universe", "View > Other Displays > Universe", Some("Alt+7")),
    ("window.sketch", "Sketch", "Window > Sketch", None),
    ("window.video", "Video", "Window > Video", Some("Cmd+9")),
    ("window.video_universe", "Video Universe", "Window > Video Universe", None),
    ("window.automation", "Automation", "Window > Automation", Some("Cmd+4")),
    ("window.color_palette", "Color Palette", "Window > Color Palette", None),
    ("window.disk_usage", "Disk Usage", "Window > Disk Usage", None),
    ("window.system_usage", "System Usage", "Window > System Usage", None),
    ("window.task_manager", "Task Manager", "Window > Task Manager", Some("Alt+'")),
    ("window.metadata", "Metadata Inspector", "Window > Metadata Inspector", None),
    ("window.event_list", "MIDI Event List", "Window > MIDI Event List", Some("Alt+=")),
    ("window.transcript", "Transcript", "Window > Transcript", None),
    ("window.midi_keyboard", "MIDI Keyboard", "Window > MIDI Keyboard", Some("Shift+K")),
    ("window.workspace", "Workspace", "Window > New Workspace > Default", Some("Alt+I")),
    ("window.workspace_new", "New Workspace Window", "Window > New Workspace > Media Browser", None),
    ("window.workspace_presets", "Workspace", "Window > New Workspace > Track Presets", None),
    ("window.workspace_sounds", "Workspace", "Window > New Workspace > Soundbase", None),
    ("window.workspace_front", "Workspaces to Front", "Window > Workspaces > Bring to Front", Some("Alt+J")),
    ("window.workspace_close", "Close All Workspaces", "Window > Workspaces > Close All Workspaces", None),
    ("window.configurations", "Window Configuration List", "Window > Configurations > Window Configuration List", Some("Cmd+Alt+J")),
    ("window.config_new", "New Configuration", "Window > Configurations > New Configuration...", None),
    ("window.config_update", "Update Active Configuration", "Window > Configurations > Update Active Configuration", None),
    ("window.config_recall", "Recall Window Configuration", "", None),
    ("window.config_import", "Import from Session…", "Window > Configurations > Import from Session…", None),
    ("window.layout_undo", "Undo Layout Recall", "", None),
    ("window.layout_redo", "Redo Layout Recall", "", None),
    ("window.config_auto_update", "Auto-Update Active Configuration", "Window > Configurations > Auto-Update Active Configuration", None),
    ("window.renderer", "Renderer", "Window > Renderer", None),
    ("window.ui_customization", "UI Customization", "Window > UI Customization", None),
    ("window.arrange_tile", "Tile", "Window > Arrange > Tile", None),
    ("window.arrange_tile_h", "Tile Horizontal", "Window > Arrange > Tile Horizontal", None),
    ("window.arrange_tile_v", "Tile Vertical", "Window > Arrange > Tile Vertical", None),
    ("window.arrange_cascade", "Cascade", "Window > Arrange > Cascade", None),
    ("window.midi_front", "MIDI Editors to Front", "Window > MIDI Editors > Bring to Front", None),
    ("window.midi_back", "MIDI Editors to Back", "Window > MIDI Editors > Send to Back", None),
    ("window.clip_effects", "Clip Effects", "Window > Clip Effects", None),
    ("window.clip_effects_dock", "Clip Effects", "View > Other Displays > Lower Dock > Clip Effects", Some("Alt+6")),
    ("window.search", "Search", "Window > Pro Tools Search", Some("Cmd+Ctrl+S")),
    ("window.score", "Score Editor", "Window > Score Editor", Some("Cmd+Ctrl+=")),
    ("window.beat_detective", "Beat Analysis", "", None),
    ("window.tempo_ops", "Tempo Operations", "", None),
    ("window.time_ops", "Time Operations", "", None),
    ("window.midi_ops", "MIDI Operations", "", None),
    ("window.rtp", "MIDI Real-Time Properties", "", None),
    ("window.import_aaf", "Import Session Data (AAF)", "", None),
    ("window.playback_engine", "Playback Engine", "", None),
    ("ui.audio_device", "Audio Device", "", None),
    ("window.io_setup", "I/O Setup", "", None),
    ("window.shortcuts", "Keyboard Shortcuts", "", None),
    ("view.mix_section", "Mix Window View", "", None),
    ("view.bus_users", "Show Bus Users", "", None),
    ("view.scroll_into_view", "Scroll Into View", "", None),
    ("ui.new_tracks_dialog", "New Tracks…", "", None),
    ("ui.bounce_dialog", "Bounce Mix…", "", None),
    ("ui.set", "Set UI State", "", None),
    ("ui.save_logs", "Save Logs", "", None),
    ("ui.open_score_handoff", "Open Score in Notation App...", "File > Export > Open Score in Notation App...", None),
    ("ui.recent.remove", "Remove Recent Session", "", None),
    ("ui.save_session_template", "Save Session Template in Category", "", None),
    ("ui.session_import_profile", "Session Import Profile", "", None),
    ("ui.language", "Language", "", None),
    ("ui.theme", "Appearance", "", None),
    ("ui.reduce_visual_effects", "Reduce Visual Effects", "", None),
    ("automation.write_back_to_punch", "Write Back to Punch", "", None),
    ("automation.write_to_end_on_stop", "Write to End on Stop", "", None),
    ("automation.mute_hold", "Hold Mute in Touch", "", None),
    ("automation.latch_prime", "Prepare Latch Automation", "", None),
    ("automation.release_latched", "Release Latched Automation", "", None),
    ("automation.preview", "Fader Automation Preview", "", None),
    ("ui.undo_levels", "Levels of Undo", "", None),
    ("ui.auto_name_separated_clips", "Auto-Name Separated Clips", "", None),
    ("ui.auto_name_memory_locations", "Auto-Name Memory Locations when Playing", "", None),
    ("ui.auto_marker_color", "Randomize Marker Color Upon Creation", "", None),
    ("ui.clip_gain_nudge", "Clip Gain Nudge Value", "", None),
    ("ui.audio_clip_double_click", "Double-Clicking an Audio Clip Opens", "", None),
    ("ui.new_tracks_tick_timebase", "New Tracks Default to Tick Timebase", "", None),
    ("ui.new_audio_tracks_elastic", "Elastic Audio for New Audio Tracks", "", None),
    ("ui.new_playlists_at_top", "Add New Playlists", "", None),
    ("ui.auto_click_track", "Create a click track in new sessions", "", None),
    ("ui.session_checkpoints", "Session Checkpoints", "", None),
    ("ui.session_launcher", "Session Launcher", "", None),
    ("ui.score_entry", "Score Entry Defaults", "", None),
    ("ui.sends_default", "Sends Default to", "", None),
    ("ui.zoom_toggle_settings", "Zoom Toggle Settings", "", None),
    ("ui.agent_settings", "Agent Settings", "", None),
    ("ui.headphone_profile", "Personal Headphone Calibration", "", None),
];

/// Extra catalog mappings handled by the UI layer.
pub fn ui_aliases() -> Vec<(&'static str, &'static str)> {
    let mut v: Vec<(&str, &str)> = UI_COMMANDS.iter().filter(|c| !c.2.is_empty()).map(|c| (c.2, c.0)).collect();
    v.extend(mix_view_aliases().iter().copied());
    v.extend(AUDIOSUITE.iter().map(|(p, _)| (*p, "audiosuite.process")));
    v.extend(MENU_WINDOWS.iter().copied());
    v
}

/// Mix-view menu paths, allocated once. Rebuilding them on every menu draw leaked a copy per frame.
fn mix_view_aliases() -> &'static [(&'static str, &'static str)] {
    static ALIASES: std::sync::OnceLock<Vec<(&str, &str)>> = std::sync::OnceLock::new();
    ALIASES.get_or_init(|| {
        [
            "Inserts A-E",
            "Inserts F-J",
            "Sends A-E",
            "Sends F-J",
            "I/O",
            "Track Color",
            "Comments",
            "EQ Curve",
            "Meters and Faders",
            "Delay Compensation",
            "HEAT",
            "All",
            "Minimal",
            "Mic Preamps",
            "Instruments",
            "Object",
        ]
        .into_iter()
        .map(|sec| {
            let path: &'static str = Box::leak(format!("View > Mix Window Views > {sec}").into_boxed_str());
            (path, "view.mix_section")
        })
        .collect()
    })
}

/// AudioSuite catalog entries → our processes (functional equivalents, our own plugins).
pub const AUDIOSUITE: &[(&str, &str)] = &[
    ("AudioSuite > EQ > Channel Strip", "channel_strip"),
    ("AudioSuite > EQ > EQ3 1-Band", "eq_1band"),
    ("AudioSuite > EQ > EQ3 7-Band", "eq_7band"),
    ("AudioSuite > Dynamics > BF-76", "compressor"),
    ("AudioSuite > Dynamics > Channel Strip", "channel_strip"),
    ("AudioSuite > Dynamics > Dyn3 Compressor/Limiter", "compressor"),
    ("AudioSuite > Dynamics > Dyn3 De-Esser", "de_esser"),
    ("AudioSuite > Dynamics > Dyn3 Expander/Gate", "expander_gate"),
    ("AudioSuite > Dynamics > Maxim", "maximizer"),
    ("AudioSuite > Pitch Shift > Pitch II", "pitch_shift"),
    ("AudioSuite > Pitch Shift > Pitch Shift Legacy", "pitch_shift"),
    ("AudioSuite > Pitch Shift > Time Shift", "time_stretch"),
    ("AudioSuite > Pitch Shift > Vari-Fi", "speed_ramp"),
    ("AudioSuite > Reverb > D-Verb", "room_reverb"),
    ("AudioSuite > Delay > Mod Delay III", "mod_delay"),
    ("AudioSuite > Modulation > Sci-Fi", "ring_mod"),
    ("AudioSuite > Harmonic > Eleven Lite", "saturator"),
    ("AudioSuite > Harmonic > Lo-Fi", "lofi"),
    ("AudioSuite > Harmonic > Recti-Fi", "rectifier"),
    ("AudioSuite > Harmonic > SansAmp PSA-1", "saturator"),
    ("AudioSuite > Other > DC Offset Removal", "dc_offset_removal"),
    ("AudioSuite > Other > Duplicate", "duplicate"),
    ("AudioSuite > Other > Gain", "gain"),
    ("AudioSuite > Other > Invert", "invert"),
    ("AudioSuite > Other > Normalize", "normalize"),
    ("AudioSuite > Other > Reverse", "reverse"),
    ("AudioSuite > Other > Signal Generator", "signal_generator"),
    ("AudioSuite > Other > Time Compression Expansion", "time_stretch"),
];

/// Commands that open a dialog when invoked from a menu (programmatic calls never do).
const DIALOG_COMMANDS: &[&str] = &[
    "setup.midi_studio",
    "clip.clear",
    "clip.unloop",
    "clip.group_gain",
    "clip.pitch_shift",
    "clip.replace_field_recorder_channel",
    "clip.expand_field_recorder",
    "clip.expand_field_recorder_takes",
    "track.new",
    "track.midi_patch_names",
    "track.midi_program_output",
    "setup.midi_external_monitor",
    "track.rename_batch",
    "track.duplicate",
    "track.delete",
    "file.bounce_mix",
    "file.export_session_text",
    "file.find_missing_audio",
    "session.new",
    "file.import_audio",
    "file.import_adm",
    "file.export_adm",
    "file.export_adm_bundle",
    "file.export_ptx",
    "file.import_midi",
    "file.import_session_data",
    "session.open",
    "shared_project.open",
    "shared_project.status",
    "shared_project.revisions",
    "shared_project.checkpoints",
    "shared_project.create",
    "shared_project.export_local",
    "session.missing_plugins",
    "session.save",
    "session.save_as",
    "session.save_copy",
    "track.group",
    "edit.repeat",
    "edit.shift",
    "edit.offset_crossfade_in",
    "edit.offset_crossfade_out",
    "edit.fades_create",
    "automation.copy_to_send",
    "setup.session",
    "setup.disk_allocation",
    "event.input_quantize",
    "event.quantize",
    "event.transpose",
    "event.meter",
    "event.renumber_bars",
    "event.add_key_change",
    "event.identify_beat",
    "edit.strip_silence",
    "clip.auto_rename",
    "clip.rename",
    "clip.capture",
    "clip.rename_batch",
    "clip.loop",
    "clip.elastic_properties",
    "edit.extract_audio_as_midi",
];

/// Shared menu hierarchy for egui and native desktop hosts.
pub struct MenuNode {
    pub label: String,
    pub path: String,
    pub children: Vec<MenuNode>,
}

fn insert_path(roots: &mut Vec<MenuNode>, line: &str) {
    let parts: Vec<&str> = line.split(" > ").collect();
    let mut level = roots;
    let mut path = String::new();
    for (i, p) in parts.iter().enumerate() {
        if i > 0 {
            path.push_str(" > ");
        }
        path.push_str(p);
        let idx = match level.iter().position(|n| n.path == path) {
            Some(i) => i,
            None => {
                level.push(MenuNode { label: display_menu_label(&path, p), path: path.clone(), children: Vec::new() });
                level.len() - 1
            }
        };
        let Some(node) = level.get_mut(idx) else { break };
        level = &mut node.children;
    }
}

/// Offline leaves whose name waits on RFC-0029. They keep the catalog's own text and are listed
/// beside the processor that implements them, so no menu item disappears.
const DEFERRED_LABELS: &[&str] = &["AudioSuite > Pitch Shift > Pitch Shift Legacy", "AudioSuite > Other > Time Compression Expansion"];

/// Display names come from our processor registry; paths remain legacy automation keys.
fn display_menu_label(path: &str, fallback: &str) -> String {
    if DEFERRED_LABELS.contains(&path) {
        return fallback.to_string();
    }
    if let Some((_, process)) = AUDIOSUITE.iter().find(|(key, _)| *key == path) {
        if let Some(info) = soundcraft_dsp::plugin_info(process) {
            return info.name.to_string();
        }
        let label = match *process {
            "pitch_shift" => "Pitch Shift",
            "time_stretch" => "Time Stretch",
            "speed_ramp" => "Speed Ramp",
            _ => fallback,
        };
        return label.to_string();
    }
    soundcraft_engine::feature_names::display_label(fallback).to_string()
}

pub fn tree() -> Vec<MenuNode> {
    let mut roots: Vec<MenuNode> = Vec::new();
    let mut processors = std::collections::HashSet::new();
    for line in catalog::catalog() {
        // Several legacy entries map to one processor. List it once per category,
        // while keeping every historical path accepted by command_for_path. A deferred leaf keeps
        // its own catalog name, so it is not folded into the processor it shares.
        if !DEFERRED_LABELS.contains(&line)
            && let Some((_, process)) = AUDIOSUITE.iter().find(|(path, _)| *path == line)
        {
            let category = line.rsplit_once(" > ").map_or(line, |(category, _)| category);
            if !processors.insert((category, *process)) {
                continue;
            }
        }
        insert_path(&mut roots, line);
        if line == "Options > Loop Record" {
            insert_path(&mut roots, "Options > Color Loop Takes");
        }
    }
    insert_path(&mut roots, "File > Import > Sliced WAVE Loop…");
    #[cfg(not(target_arch = "wasm32"))]
    insert_path(&mut roots, "File > Import > Sliced REX Loop…");
    #[cfg(not(target_arch = "wasm32"))]
    insert_path(&mut roots, "File > Export > Session as Pro Tools (PTX)...");
    insert_path(&mut roots, "File > Bounce Movie...");
    insert_path(&mut roots, "Window > Reset Panel Layout");
    insert_path(&mut roots, "Window > Sketch");
    insert_path(&mut roots, "Edit > Clear Front Layer");
    insert_path(&mut roots, "Clip > Link MIDI Clips");
    insert_path(&mut roots, "Edit > Nudge Clip Content Left");
    insert_path(&mut roots, "Edit > Nudge Clip Content Right");
    insert_path(&mut roots, "Edit > Selection > Shrink Edit Start to Next Edit Point");
    insert_path(&mut roots, "Edit > Selection > Nudge Edit Range Left");
    insert_path(&mut roots, "Edit > Selection > Nudge Edit Range Right");
    for path in [
        "Edit > Selection > Copy Range Endpoint > Edit Start to Timeline",
        "Edit > Selection > Copy Range Endpoint > Edit End to Timeline",
        "Edit > Selection > Copy Range Endpoint > Timeline Start to Edit",
        "Edit > Selection > Copy Range Endpoint > Timeline End to Edit",
        "Edit > Selection > Nudge Edit Endpoint > Start Earlier",
        "Edit > Selection > Nudge Edit Endpoint > Start Later",
        "Edit > Selection > Nudge Edit Endpoint > End Earlier",
        "Edit > Selection > Nudge Edit Endpoint > End Later",
    ] {
        insert_path(&mut roots, path);
    }
    insert_path(&mut roots, "Edit > Selection > Mark Edit Start at Playhead");
    insert_path(&mut roots, "Edit > Selection > Mark Edit End at Playhead");
    insert_path(&mut roots, "Edit > Selection > Select Clips Inside Edit Range");
    insert_path(&mut roots, "Edit > Selection > Select Clips Overlapping Edit Range");
    insert_path(&mut roots, "Edit > Selection > Convert Selected Clips to Edit Range");
    insert_path(&mut roots, "Edit > Selection > Audition Selection Lead-In");
    insert_path(&mut roots, "Edit > Selection > Audition Selection Tail");
    insert_path(&mut roots, "Edit > Selection > Audition Selection Start");
    insert_path(&mut roots, "Edit > Selection > Audition Selection End");
    insert_path(&mut roots, "Options > Monitor MIDI on Selected Instrument");
    insert_path(&mut roots, "Options > Fit MIDI Recordings to Bars");
    insert_path(&mut roots, "Options > Record at Half Speed");
    insert_path(&mut roots, "View > Waveforms > Increase Selected Track Scale");
    insert_path(&mut roots, "View > Waveforms > Decrease Selected Track Scale");
    insert_path(&mut roots, "View > Waveforms > Match to Top Audio Track");
    insert_path(&mut roots, "Edit > Paste Special > Merge Automation");
    insert_path(&mut roots, "Edit > Copy Special > Percussion as MIDI");
    insert_path(&mut roots, "Edit > Extract MIDI from Audio...");
    insert_path(&mut roots, "Edit > Automation > Glide and Hold to Next Breakpoint");
    insert_path(&mut roots, "Edit > Automation > Add Breakpoint at Previous Value");
    insert_path(&mut roots, "Edit > Automation > Add Breakpoint at Next Value");
    // Not in the observed catalog either; Pro Tools lists it right under Identify Sync Point.
    if let Some(clip) = roots.iter_mut().find(|n| n.path == "Clip") {
        let at = clip.children.iter().position(|n| n.path == "Clip > Identify Sync Point").map_or(clip.children.len(), |i| i + 1);
        clip.children.insert(at, MenuNode { label: "Remove Sync Point".into(), path: "Clip > Remove Sync Point".into(), children: Vec::new() });
    }
    // Not in the incumbent catalog: room tone fills gaps left by edits (and by Strip Silence) with
    // recorded silence, so it sits right under Strip Silence.
    if let Some(edit) = roots.iter_mut().find(|n| n.path == "Edit") {
        let at = edit.children.iter().position(|n| n.path == "Edit > Strip Silence").map_or(edit.children.len(), |i| i + 1);
        let leaf = |label: &str| MenuNode { label: label.into(), path: format!("Edit > Room Tone > {label}"), children: Vec::new() };
        let children = vec![leaf("Set Room Tone"), leaf("Fill Gaps with Room Tone"), leaf("Clear Room Tone")];
        edit.children.insert(at, MenuNode { label: "Room Tone".into(), path: "Edit > Room Tone".into(), children });
    }
    // Not in the incumbent catalog, but the only UI path to an empty MIDI clip (#282).
    // It creates a clip rather than acting on the selected ones, so it leads the Clip menu.
    insert_path(&mut roots, "Clip > New MIDI Clip");
    if let Some(clip) = roots.iter_mut().find(|n| n.path == "Clip") {
        clip.children.rotate_right(1);
    }
    insert_path(&mut roots, "Clip > Replace with Field Recorder Channel...");
    insert_path(&mut roots, "Clip > Expand Field Recorder Channels...");
    for (path, _) in MENU_WINDOWS {
        insert_path(&mut roots, path);
    }
    roots
}

pub fn menu_bar(app: &mut SoundApp, ui: &mut egui::Ui) {
    let t = crate::theme::Tokens::current();
    let menu_entries_enabled = !app.ui.show_preferences;
    let preferences_enabled = preferences_menu_enabled(app);
    egui::Panel::top("menu_bar").exact_size(24.0).frame(egui::Frame::NONE.fill(t.menu_bar).inner_margin(egui::Margin::symmetric(8, 2))).show(
        ui,
        |ui| {
            egui::MenuBar::new().ui(ui, |ui| {
                ui.menu_button(crate::localization::text("SoundCraft"), |ui| {
                    ui.add_enabled_ui(menu_entries_enabled, |ui| {
                        if ui.button(crate::localization::text("About SoundCraft")).clicked() {
                            app.ui.show_about = true;
                        }
                        if ui.add_enabled(preferences_enabled, egui::Button::new(crate::localization::text("Preferences..."))).clicked() {
                            let _ = app.run("setup.preferences", json!({"value": true}));
                        }
                        // Nightly has no in-app updater: ArtCraft Launcher installs and updates it.
                        if app.update_services_allowed() && ui.button(crate::localization::text("Check for Updates…")).clicked() {
                            let _ = app.run("app.checkForUpdates", json!({}));
                        }
                        if ui.button(crate::localization::text("Session Info")).clicked() {
                            app.ui.show_session_info = true;
                        }
                        if ui.button(crate::localization::text("Session Audio Health")).clicked() {
                            let _ = app.run("window.audio_health", json!({"value": true}));
                        }
                        ui.separator();
                        if ui.button(crate::localization::text("Quit")).clicked() {
                            let _ = crate::dialogs::run_or_ask(app, "app.quit", json!({}));
                        }
                    });
                });
                let extra = ui_aliases();
                for root in tree() {
                    ui.menu_button(crate::localization::text(&root.label), |ui| {
                        scrolling(ui, |ui| {
                            ui.add_enabled_ui(menu_entries_enabled, |ui| {
                                if root.path == "Edit" && !cfg!(target_arch = "wasm32") {
                                    crate::midi_clipboard::menu(app, ui);
                                }
                                for c in &root.children {
                                    menu_node(app, ui, c, &extra);
                                    if c.path == "File > Open" {
                                        crate::recent::menu(app, ui);
                                    }
                                    if c.path == "Track > New..." {
                                        instrument_menu(app, ui);
                                    }
                                    if c.path == "Track > Commit..." {
                                        commit_automation_menu(app, ui, None);
                                        commit_routing_menu(app, ui, None);
                                        commit_precision_menu(app, ui, None);
                                        let multiple = app.engine.session().edit.selected_tracks.len() > 1;
                                        if ui.add_enabled(multiple, egui::Button::new(crate::localization::text("Commit Tracks Together"))).clicked()
                                        {
                                            let _ = app.run("track.commit", json!({"placement": "grouped"}));
                                            ui.close();
                                        }
                                        for (label, source_action) in
                                            [("Commit and Keep Source", "keep"), ("Commit and Deactivate Source", "inactive")]
                                        {
                                            if ui.button(crate::localization::text(label)).clicked() {
                                                let _ = app.run("track.commit", json!({"source_action": source_action}));
                                                ui.close();
                                            }
                                        }
                                        let selected = !app.engine.session().edit.selection.is_empty();
                                        if ui.add_enabled(selected, egui::Button::new(crate::localization::text("Commit Selection"))).clicked() {
                                            let _ = app.run("track.commit", json!({"selection": true}));
                                            ui.close();
                                        }
                                        if ui.button(crate::localization::text("Commit as Separate Clips")).clicked() {
                                            let _ = app.run("track.commit", json!({"preserve_clips": true}));
                                            ui.close();
                                        }
                                        if ui.button(crate::localization::text("Commit and Merge Overlapping Tails")).clicked() {
                                            let _ = app.run("track.commit", json!({"merge_tails": true}));
                                            ui.close();
                                        }
                                    }
                                }
                                if root.path == "Track" {
                                    freeze_tracks_menu(app, ui);
                                }
                                if root.path == "AudioSuite" {
                                    ui.separator();
                                    crate::dialogs::hosted_effect_menu(app, ui);
                                    ui.label(
                                        egui::RichText::new(crate::localization::text("Processes selected clips offline")).small().color(t.text_dim),
                                    );
                                }
                                if root.path == "Window" {
                                    ui.separator();
                                    if ui.button(crate::localization::text("Loudness Meter")).clicked() {
                                        let _ = app.run("window.loudness", json!({"value": true}));
                                        ui.close();
                                    }
                                    let mut separate = app.ui.mix_separate;
                                    if ui
                                        .checkbox(&mut separate, crate::localization::text("Mix in Separate Window"))
                                        .on_hover_text(crate::localization::text("Show Edit and Mix at once, e.g. one per monitor"))
                                        .changed()
                                    {
                                        let _ = run_ui_command(app, "window.mix_separate", &json!({"value": separate}));
                                        ui.close();
                                    }
                                }
                            })
                        });
                    });
                }
                let title = format!(
                    "{}{}  —  {}",
                    app.engine.session().name,
                    if app.engine.is_dirty() { " *" } else { "" },
                    if app.ui.window == MainWindow::Edit || app.ui.mix_separate {
                        crate::localization::text("Edit")
                    } else {
                        crate::localization::text("Mix")
                    }
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(egui::RichText::new(title).color(t.text_dim));
                    let frozen = soundcraft_engine::cmd::frozen_track_ids(app.engine.session()).count();
                    if frozen > 0 {
                        ui.label(crate::localized_format!("Frozen tracks ({count})", count = frozen));
                    }
                });
            });
        },
    );
}

/// A menu taller than the window scrolls instead of running off its bottom edge (#1482).
fn scrolling<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let max_h = (ui.ctx().content_rect().height() - 40.0).max(120.0);
    egui::ScrollArea::vertical().max_height(max_h).show(ui, add).inner
}

/// Track › Instrument: the instrument picker for the selected instrument track (#374).
fn instrument_menu(app: &mut SoundApp, ui: &mut egui::Ui) {
    match instrument_track(app.engine.session()) {
        Some(id) => {
            ui.menu_button(crate::localization::text("Instrument"), |ui| crate::mix_window::instrument_menu(app, ui, id));
        }
        None => {
            ui.add_enabled(false, egui::Button::new(crate::localization::text("Instrument")))
                .on_disabled_hover_text(crate::localization::text("Select an instrument track"));
        }
    }
}

/// The first selected instrument track, in track order.
fn instrument_track(s: &soundcraft_model::Session) -> Option<soundcraft_model::TrackId> {
    s.tracks.iter().find(|t| t.kind == soundcraft_model::TrackKind::Instrument && s.edit.selected_tracks.contains(&t.id)).map(|t| t.id)
}

fn menu_node(app: &mut SoundApp, ui: &mut egui::Ui, n: &MenuNode, extra: &[(&str, &str)]) {
    if !n.children.is_empty() {
        ui.menu_button(crate::localization::text(&n.label).to_string(), |ui| {
            scrolling(ui, |ui| {
                for c in &n.children {
                    menu_node(app, ui, c, extra);
                }
            });
        });
        return;
    }
    let id = command_for_path(&n.path, extra);
    let (enabled, checked) = item_state(app, &n.path, id.as_deref());
    let label = live_label(app, id.as_deref()).unwrap_or_else(|| crate::localization::text(&n.label).to_string());
    if let Some(id @ "options.color_loop_takes") = id.as_deref() {
        let mut checked = checked;
        if ui.add_enabled(enabled, egui::Checkbox::new(&mut checked, label)).changed() {
            invoke_menu(app, id, &n.path);
            ui.close();
        }
        return;
    }
    let label = if checked { format!("✔ {label}") } else { label };
    let shortcut = id.as_deref().and_then(shortcut_for).unwrap_or("");
    let btn = egui::Button::new(label).shortcut_text(crate::shortcuts::display_shortcut(shortcut, ui.ctx().os().is_mac()));
    let response = ui.add_enabled(enabled, btn);
    let response =
        if catalog::is_placeholder(&n.path) { response.on_disabled_hover_text(crate::localization::text("Not available yet.")) } else { response };
    if response.clicked()
        && let Some(id) = id
    {
        invoke_menu(app, &id, &n.path);
        ui.close();
    }
}

/// Resolve the command behind a menu leaf, including UI dialog overrides.
pub fn command_for_path(path: &str, extra: &[(&str, &str)]) -> Option<String> {
    catalog::implemented_by(path, extra).or_else(|| MENU_WINDOWS.iter().find(|(p, _)| *p == path).map(|(_, w)| w.to_string()))
}

/// Enabled and checked state shared by all menu presentations.
pub fn item_state(app: &SoundApp, path: &str, id: Option<&str>) -> (bool, bool) {
    let enabled = if app.ui.show_preferences || catalog::is_placeholder(path) {
        false
    } else {
        match id {
            Some("setup.preferences") => preferences_menu_enabled(app),
            Some(i)
                if i.starts_with("window.")
                    || i.starts_with("view.mix_section")
                    || matches!(i, "audiosuite.process" | "ui.dock" | "ui.dock.reset") =>
            {
                true
            }
            Some(i) => soundcraft_engine::find_command(i).is_some_and(|c| (c.enabled)(&app.engine).is_ok() && !app.engine.blocked_while_recording(i)),
            None => false,
        }
    };
    (enabled, checked_state(app, path, id))
}

/// Preferences cannot replace audio resources while transport is active or another Preferences
/// instance is already modal.
fn preferences_menu_enabled(app: &SoundApp) -> bool {
    !app.ui.show_preferences && !app.is_playing() && !app.engine.transport.recording
}

fn checked_state(app: &SoundApp, path: &str, id: Option<&str>) -> bool {
    let e = &app.engine.session().edit;
    match id {
        Some("options.solo_mode") => match path.rsplit(" > ").next().unwrap_or_default() {
            name if name.starts_with("SIP") => e.solo_mode.split('+').next() == Some("sip"),
            name if name.starts_with("AFL") => e.solo_mode.split('+').next() == Some("afl"),
            name if name.starts_with("PFL") => e.solo_mode.split('+').next() == Some("pfl"),
            name if name.starts_with("X-OR") => e.solo_mode.contains("xor"),
            _ => false,
        },
        Some("options.loop_playback") => e.loop_playback,
        Some("options.loop_record") => e.loop_record,
        Some("options.quickpunch") => e.quickpunch,
        Some("options.trackpunch") => e.record_mode == "trackpunch",
        Some("options.pre_post_roll") => e.pre_post_roll,
        Some("options.record_half_speed") => e.flag("options.record_half_speed"),
        Some("options.link_timeline_edit") => e.link_timeline_edit,
        Some("options.link_track_edit") => e.link_track_edit,
        Some("options.insertion_follows_playback") => e.insertion_follows_playback,
        Some("options.tab_to_transient") => e.tab_to_transient,
        Some("options.align_audio_import_tail") => e.flag("options.align_audio_import_tail"),
        Some("options.automation_follows_edit") => e.automation_follows_edit,
        Some("options.markers_follow_edit") => e.markers_follow_edit,
        Some("options.click") => e.click,
        Some("options.midi_thru") => soundcraft_model::midi_thru_enabled(e),
        Some("options.midi_follow_selection") => e.flag("options.midi_follow_selection"),
        Some("options.midi_record_bar_bounds") => e.flag("options.midi_record_bar_bounds"),
        Some("options.color_loop_takes") => e.flag("options.color_loop_takes"),
        Some("options.delay_compensation") => e.delay_compensation,
        Some("clip.gain_bypass") => {
            let session = app.engine.session();
            let ids = soundcraft_engine::cmd::clip_ids_param(&app.engine, &json!({}));
            let mut clips = ids.into_iter().filter(|&id| session.find_clip(id).is_some_and(|(_, clip)| clip.is_audio())).peekable();
            clips.peek().is_some() && clips.all(|id| soundcraft_model::clip_gain::bypassed(e, id))
        }
        Some("options.analog_saturation") => soundcraft_model::console::ConsoleColoration::of(e).enabled,
        Some("options.pre_fader_metering") => e.pre_fader_metering,
        Some("view.ruler") => path.rsplit(" > ").next().map(ruler_id).is_some_and(|r| e.rulers.iter().any(|x| x == r)),
        Some("view.main_counter") => path.rsplit(" > ").next().map(ruler_id).is_some_and(|r| e.main_counter.id() == r),
        Some("view.edit_pinned_tracks") => soundcraft_engine::cmd::pinned_tracks_visible(app.engine.session()),
        Some("window.mix") => app.ui.window == MainWindow::Mix,
        Some("window.edit") => app.ui.window == MainWindow::Edit,
        Some("window.track_list") => app.ui.show_tracks_list,
        Some("window.clip_list_view") | Some("window.clip_list") => app.ui.show_clip_list,
        Some("window.narrow_mix") => app.ui.narrow_mix,
        Some("window.renderer") => app.extra.show_renderer,
        Some("window.ui_customization") => app.extra.show_ui_customization,
        Some("window.config_auto_update") => app.extra.auto_update_config,
        Some("view.mix_section") => path.rsplit(" > ").next().map(mix_section_id).is_some_and(|s| app.ui.mix_views.iter().any(|v| v == s)),
        _ => false,
    }
}

fn ruler_id(label: &str) -> &'static str {
    match label {
        "Bars|Beats" => "bars_beats",
        "Min:Secs" => "min_secs",
        "Timecode" => "timecode",
        "Feet+Frames" => "feet_frames",
        "Samples" => "samples",
        "Tempo" => "tempo",
        "Meter" => "meter",
        "Markers" => "markers",
        "Key Signature" => "key",
        "Chord Symbols" => "chords",
        _ => "",
    }
}

fn mix_section_id(label: &str) -> &'static str {
    match label {
        "Inserts A-E" => "inserts_ae",
        "Inserts F-J" => "inserts_fj",
        "Sends A-E" => "sends_ae",
        "Sends F-J" => "sends_fj",
        "I/O" => "io",
        "Track Color" => "color",
        "Comments" => "comments",
        "EQ Curve" => "eq_curve",
        "Meters and Faders" => "meters",
        "Delay Compensation" => "delay_compensation",
        "HEAT" => "analog_saturation",
        "All" => "all",
        "Minimal" => "minimal",
        "Mic Preamps" => "mic_preamps",
        "Instruments" => "instruments",
        "Object" => "object",
        _ => "",
    }
}

/// Parameters implied by the menu item a command was reached through.
fn params_for(path: &str, id: &str) -> Value {
    let leaf = path.rsplit(" > ").next().unwrap_or("");
    match id {
        "view.ruler" => json!({"ruler": ruler_id(leaf)}),
        "view.main_counter" => json!({"format": ruler_id(leaf)}),
        "options.scrolling" => {
            json!({"mode": match leaf { "No Scrolling" => "none", "After Playback" => "after_playback", "Continuous" => "continuous", "Center Playhead" => "center", _ => "page" }})
        }
        "options.solo_mode" => {
            json!({"mode": if leaf.starts_with("AFL") { "afl" } else if leaf.starts_with("PFL") { "pfl" } else { "sip" }, "xor": leaf.starts_with("X-OR")})
        }
        "clip.rating" => json!({"rating": leaf.parse::<u8>().unwrap_or(0)}),
        "track.change_width" => json!({"format": leaf}),
        "view.mix_section" => json!({"section": mix_section_id(leaf)}),
        "audiosuite.process" => json!({"process": AUDIOSUITE.iter().find(|(p, _)| *p == path).map_or("", |(_, x)| *x)}),
        _ => json!({}),
    }
}

/// `ui.agent_settings`: the agent settings of Preferences › AI Agents
/// (`{controlPort?, readRoot?, writeRoot?, whenAppClosed?: launch|headless|error}`); without params,
/// the settings and where the agents link stands.
#[cfg(not(target_arch = "wasm32"))]
fn agent_settings(app: &mut SoundApp, p: &Value) -> Result<Value, String> {
    // Agent folders in force: an agent's request, or input it queued (clicks through Preferences).
    // The agent settings choose those folders, so only the person changes them.
    if p.as_object().is_some_and(|p| !p.is_empty()) && soundcraft_engine::file_access::current().is_some() {
        return Err("the agent settings choose the folders agents may use; only the person can change them, in Preferences › AI Agents".into());
    }
    match app.agents_mut() {
        Some(agents) => agents.command(p),
        None => Err("this window doesn't take agents: the ArtCraft Launcher lets agents into a Stable SoundCraft window".into()),
    }
}

#[cfg(target_arch = "wasm32")]
fn agent_settings(_: &mut SoundApp, _: &Value) -> Result<Value, String> {
    Err("agents work in the desktop app, not in the browser".into())
}

/// Menu items that open a SoundCraft window when clicked (programmatic calls still run the command).
const MENU_WINDOWS: &[(&str, &str)] = &[
    ("Setup > Appearance", "window.ui_customization"),
    ("File > Import > Session Data...", "file.import_aaf"),
    ("Setup > MIDI > MIDI Beat Clock...", "window.playback_engine"),
    ("Setup > Hardware...", "window.playback_engine"),
    ("Setup > Playback Engine...", "window.playback_engine"),
    ("Setup > MIDI > MIDI Control Surface...", "window.playback_engine"),
    ("Setup > MIDI > MIDI Input Devices...", "window.playback_engine"),
    ("Setup > MIDI > MIDI Machine Control...", "window.playback_engine"),
    ("Setup > MIDI > MIDI Timecode Input...", "window.playback_engine"),
    ("Setup > MIDI > MIDI Timecode Output...", "window.playback_engine"),
    ("Setup > I/O...", "window.io_setup"),
    ("Setup > Keyboard Shortcuts...", "window.shortcuts"),
    ("Setup > Session", "setup.session"),
    ("Event > Beat Detective", "window.beat_detective"),
    ("Event > Tempo Operations > Tempo Operations Window", "window.tempo_ops"),
    ("Event > Time Operations > Time Operations Window", "window.time_ops"),
    ("Event > MIDI Operations > MIDI Operations Window", "window.midi_ops"),
    ("Event > MIDI Operations > Step Input...", "window.midi_keyboard"),
    ("Event > MIDI Real-Time Properties", "window.rtp"),
];

/// The shortcut of an engine or window command.
pub fn shortcut_for(id: &str) -> Option<&'static str> {
    soundcraft_engine::find_command(id).map_or_else(|| UI_COMMANDS.iter().find(|c| c.0 == id).and_then(|c| c.3), |c| c.shortcut)
}

/// Undo and Redo name the step they would undo or redo; other items keep their catalog label.
pub fn live_label(app: &SoundApp, id: Option<&str>) -> Option<String> {
    let e = &app.engine;
    match id? {
        "edit.undo" => Some(e.undo_label().map_or_else(
            || crate::localization::text("Can't Undo").into(),
            |l| crate::localized_format!("Undo {l}", l = crate::localization::text(l)),
        )),
        "edit.redo" => Some(e.redo_label().map_or_else(
            || crate::localization::text("Can't Redo").into(),
            |l| crate::localized_format!("Redo {l}", l = crate::localization::text(l)),
        )),
        _ => None,
    }
}

fn options_submenu(ui: &mut egui::Ui, label: &str, contents: impl FnOnce(&mut egui::Ui)) {
    use egui::containers::menu::{MenuConfig, SubMenuButton};
    let config = MenuConfig::new().close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    SubMenuButton::new(crate::localization::text(label)).config(config).ui(ui, contents);
}

fn freeze_tracks_menu(app: &mut SoundApp, ui: &mut egui::Ui) {
    use soundcraft_model::TrackKind;
    let kinds = [(TrackKind::Audio, "Audio Tracks"), (TrackKind::Aux, "Auxiliary Tracks"), (TrackKind::Instrument, "Instrument Tracks")];
    options_submenu(ui, "Freeze Tracks by Type", |ui| {
        let key = ui.scope_id().with("freeze_types");
        let mut chosen = ui.data(|data| data.get_temp::<[bool; 3]>(key)).unwrap_or([true; 3]);
        for ((_, label), selected) in kinds.iter().zip(&mut chosen) {
            ui.checkbox(selected, crate::localization::text(label));
        }
        ui.data_mut(|data| data.insert_temp(key, chosen));
        let types: Vec<_> = kinds.iter().zip(chosen).filter_map(|((kind, _), selected)| selected.then_some(kind.id())).collect();
        for (label, value) in [("Freeze Selected Types", true), ("Unfreeze Selected Types", false)] {
            if ui.add_enabled(!types.is_empty(), egui::Button::new(crate::localization::text(label))).clicked() {
                let _ = app.run("track.freeze_all", json!({"types": types, "value": value}));
                ui.close();
            }
        }
    });
}

pub(crate) fn commit_automation_menu(app: &mut SoundApp, ui: &mut egui::Ui, tracks: Option<&[u64]>) {
    ui.menu_button(crate::localization::text("Commit Mix Automation"), |ui| {
        for (label, mode) in [("Keep Volume, Pan and Mute Editable", "editable"), ("Render Volume, Pan and Mute", "bake")] {
            if ui.button(crate::localization::text(label)).clicked() {
                let mut params = json!({"mix_automation": mode});
                if let Some(tracks) = tracks {
                    params["tracks"] = json!(tracks);
                }
                let _ = app.run("track.commit", params);
                ui.close();
            }
        }
    });
}

pub(crate) fn commit_routing_menu(app: &mut SoundApp, ui: &mut egui::Ui, tracks: Option<&[u64]>) {
    options_submenu(ui, "Commit Routing", |ui| {
        let key = ui.scope_id().with("commit_routing");
        let (mut copy_sends, mut copy_groups) = ui.data(|data| data.get_temp::<(bool, bool)>(key)).unwrap_or((true, false));
        ui.checkbox(&mut copy_sends, crate::localization::text("Copy Sends"));
        ui.checkbox(&mut copy_groups, crate::localization::text("Copy Group Membership"));
        ui.data_mut(|data| data.insert_temp(key, (copy_sends, copy_groups)));
        let returns_key = key.with("plugin_returns");
        let mut include_returns = ui.data(|data| data.get_temp::<bool>(returns_key)).unwrap_or_default();
        ui.checkbox(&mut include_returns, crate::localization::text("Include Plugin Auxiliary Returns"));
        ui.data_mut(|data| data.insert_temp(returns_key, include_returns));
        if ui.button(crate::localization::text("Commit")).clicked() {
            let mut params = json!({"copy_sends": copy_sends, "copy_groups": copy_groups, "include_plugin_returns": include_returns});
            if let Some(tracks) = tracks {
                params["tracks"] = json!(tracks);
            }
            let _ = app.run("track.commit", params);
            ui.close();
        }
    });
}

pub(crate) fn commit_precision_menu(app: &mut SoundApp, ui: &mut egui::Ui, tracks: Option<&[u64]>) {
    ui.menu_button(crate::localization::text("Commit File Precision"), |ui| {
        for (label, depth) in [("16-bit Integer", "16"), ("24-bit Integer", "24"), ("32-bit Float", "32f")] {
            if ui.button(crate::localization::text(label)).clicked() {
                let mut params = json!({"bit_depth": depth});
                if let Some(tracks) = tracks {
                    params["tracks"] = json!(tracks);
                }
                let _ = app.run("track.commit", params);
                ui.close();
            }
        }
    });
}

/// Menu-style invocation: may open a dialog.
pub fn invoke_menu(app: &mut SoundApp, id: &str, path: &str) {
    if id == "ui.open_score_handoff" {
        if app.services.launch_notation_companion.is_some() {
            app.dialogs.open_score_handoff(&app.engine, app.notation_companion.clone());
        } else {
            app.ui.status = crate::localization::text("Notation app handoff is unavailable.").into();
        }
        return;
    }
    if id == "file.import_aaf" || path == "File > Import > Session Data..." {
        let _ = crate::aaf_import::command(app, &json!({}));
        return;
    }
    if id == "setup.preferences" {
        let _ = app.run(id, json!({"value": true}));
        return;
    }
    if let Some((_, w)) = MENU_WINDOWS.iter().find(|(p, _)| *p == path)
        && w.starts_with("window.")
    {
        let _ = app.run(w, json!({"value": true}));
        return;
    }
    if id == "audiosuite.process" {
        let p = params_for(path, id);
        let process = p.get("process").and_then(Value::as_str).map(str::to_string);
        if app.ui.audiosuite != process
            && let Some(player) = &app.player
        {
            player.stop_offline_preview();
        }
        app.ui.audiosuite = process;
        return;
    }
    if wants_dialog(id) && app.dialogs.open_for_command(&app.engine, id) {
        return;
    }
    // These ids only exist to open a dialog from the menu. Programmatic `app.run` refuses them.
    if id == "ui.new_tracks_dialog" {
        let _ = app.dialogs.open_for_command(&app.engine, "track.new");
        return;
    }
    if id == "ui.bounce_dialog" {
        let _ = app.dialogs.open_for_command(&app.engine, "file.bounce_mix");
        return;
    }
    let params = params_for(path, id);
    let _ = crate::dialogs::run_or_ask(app, id, params);
}

/// Keyboard shortcut for a dialog command, or one that would close a modified session: open its
/// dialog. Returns true when handled.
pub fn invoke_shortcut_dialog(app: &mut SoundApp, id: &str) -> bool {
    if id == "file.import_aaf" {
        let _ = crate::aaf_import::command(app, &json!({}));
        return true;
    }
    (wants_dialog(id) && app.dialogs.open_for_command(&app.engine, id)) || crate::dialogs::ask_to_save(app, id, &json!({}))
}

/// Commands that open a dialog first: the listed ones, Score Setup, and anything that needs a path.
fn wants_dialog(id: &str) -> bool {
    DIALOG_COMMANDS.contains(&id)
        || matches!(id, "file.score_setup" | "file.import_wave_slices" | "file.import_rex")
        || crate::dialogs::takes_path(id)
}

fn set_session_launcher(app: &mut SoundApp, p: &Value) -> Result<Value, String> {
    let setting = |name, previous| p.get(name).map_or(Ok(previous), |value| value.as_bool().ok_or_else(|| format!("{name} must be true or false")));
    let startup = setting("startup", app.ui.launcher_at_startup)?;
    let after_close = setting("after_close", app.ui.launcher_after_close)?;
    app.recent_changed |= (startup, after_close) != (app.ui.launcher_at_startup, app.ui.launcher_after_close);
    app.ui.launcher_at_startup = startup;
    app.ui.launcher_after_close = after_close;
    Ok(json!({"startup":startup,"after_close":after_close}))
}

fn set_session_checkpoints(app: &mut SoundApp, p: &Value) -> Result<Value, String> {
    let mut prefs = app.ui.historical_checkpoints;
    if let Some(enabled) = p.get("enabled") {
        let Some(enabled) = enabled.as_bool() else {
            return Err("enabled must be true or false".into());
        };
        prefs.enabled = enabled;
    }
    if let Some(minutes) = p.get("minutes") {
        let Some(minutes) = minutes
            .as_u64()
            .and_then(|value| u32::try_from(value).ok())
            .filter(|value| (1..=crate::preferences::CheckpointPreferences::MAX_MINUTES).contains(value))
        else {
            return Err("minutes must be a whole number from 1 to 1440".into());
        };
        prefs.minutes = minutes;
    }
    if let Some(keep) = p.get("keep_backups") {
        let max = soundcraft_engine::io::MAX_SESSION_BACKUP_LIMIT;
        let Some(keep) = keep.as_u64().and_then(|v| usize::try_from(v).ok()).filter(|v| (1..=max).contains(v)) else {
            return Err(format!("keep_backups must be a whole number from 1 to {max}"));
        };
        prefs.keep_backups = keep;
    }
    if prefs.enabled != app.ui.historical_checkpoints.enabled || prefs.minutes != app.ui.historical_checkpoints.minutes {
        app.checkpoint_schedule = None;
    }
    app.ui.historical_checkpoints = prefs;
    Ok(json!({"enabled": prefs.enabled, "minutes": prefs.minutes, "keep_backups": prefs.keep_backups}))
}

fn show_bus_users(app: &mut SoundApp, params: &Value) -> Result<Value, String> {
    match params.get("bus") {
        Some(Value::Null) => app.bus_users_filter = None,
        Some(bus) => {
            let users = app.engine.execute("mix.bus_users", &json!({"bus": bus})).map_err(|error| error.to_string())?;
            app.bus_users_filter = users["bus"].as_u64().map(soundcraft_model::BusId);
            app.ui.window = MainWindow::Mix;
            app.focus_mix = app.ui.mix_separate;
        }
        None => {}
    }
    Ok(json!({"bus": app.bus_users_filter}))
}

/// Handle UI-layer commands. Returns None when `id` is not a UI command.
fn headphone_profile(app: &mut SoundApp, p: &Value) -> Result<Value, String> {
    match (p.get("path"), p.get("clear")) {
        (Some(path), None) => {
            let path = path.as_str().filter(|path| !path.trim().is_empty()).ok_or("Choose a headphone calibration file.")?;
            let profile = soundcraft_engine::io::read_headphone_profile(std::path::Path::new(path)).map_err(|error| error.to_string())?;
            app.recent_changed |= app.ui.headphone_profile.replace(profile) != Some(profile);
        }
        (None, Some(clear)) if clear.as_bool() == Some(true) => app.recent_changed |= app.ui.headphone_profile.take().is_some(),
        (None, None) => return Ok(json!({"profile":app.ui.headphone_profile})),
        _ => return Err("Pass either a calibration path or clear: true.".into()),
    }
    if let Some(player) = &app.player {
        player.set_headphone_profile(app.ui.headphone_profile);
    }
    Ok(json!({"profile":app.ui.headphone_profile}))
}

pub fn run_ui_command(app: &mut SoundApp, id: &str, p: &Value) -> Option<Result<Value, String>> {
    if id == crate::video_track::PROCESSING_COMMAND {
        return Some(crate::video_track::processing_command(app, p));
    }
    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    if id == crate::ara_editor::COMMAND {
        return Some(crate::ara_editor::command(app, p));
    }
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(result) = crate::transport_link::command(app, id, p) {
        return Some(result);
    }
    #[cfg(not(target_arch = "wasm32"))]
    if id == crate::video_output::COMMAND {
        return Some(crate::video_output::command(app, p));
    }
    #[cfg(not(target_arch = "wasm32"))]
    if id == crate::network_surface::COMMAND {
        return Some(crate::network_surface::command(app, p));
    }
    #[cfg(target_os = "linux")]
    if id == crate::sample_clock::COMMAND {
        return Some(crate::sample_clock::command(app, p));
    }
    #[cfg(not(target_arch = "wasm32"))]
    if id == "window.tempo_sync" {
        return Some(Ok(crate::tempo_sync::toggle(app, p)));
    }
    #[cfg(not(target_arch = "wasm32"))]
    if id == crate::tempo_sync::COMMAND {
        return Some(crate::tempo_sync::command(app, p, None));
    }
    if id == crate::edit_window::TRACK_REGION_FOCUS_COMMAND {
        return Some(crate::edit_window::switch_track_region(app));
    }
    if matches!(id, "ui.preset_cycle_start" | "ui.preset_cycle_use" | "ui.preset_cycle_cancel") {
        return Some(crate::panels::preset_cycle_command(app, id, p));
    }
    if let Some(result) = crate::dialogs::offline_preset_command(app, id, p) {
        return Some(result);
    }
    if id == "ui.save_session_template" {
        return Some(crate::dialogs::session_templates::save_in_category(app, p));
    }
    if id == crate::dialogs::session_import_profiles::COMMAND {
        return Some(crate::dialogs::session_import_profiles::command(app, p));
    }
    if id == "ui.headphone_profile" {
        return Some(headphone_profile(app, p));
    }
    if id == "ui.agent_settings" {
        return Some(agent_settings(app, p));
    }
    if id == "window.import_aaf" {
        return Some(crate::aaf_import::command(app, p));
    }
    if matches!(id, "ui.dock" | "ui.dock.reset") {
        return Some(crate::docking::command(app, id, p));
    }
    if let Some(v) = crate::extra_windows::run(app, id, p) {
        return Some(Ok(v));
    }
    if id == "ui.audio_device" {
        return Some(crate::windows::audio_device_command(app, p));
    }
    // Menu clicks never get here: Setup › Playback Engine / Hardware open the window
    // (`MENU_WINDOWS`). A programmatic call applies the open device instead.
    if matches!(id, "setup.playback_engine" | "setup.hardware") {
        return Some(crate::windows::setup_audio_command(app, id, p));
    }
    let toggle = |v: &mut bool| {
        *v = p.get("value").and_then(Value::as_bool).unwrap_or(!*v);
        json!({"value": *v})
    };
    let r = match id {
        "ui.recent.remove" => {
            let Some(path) = p.get("path").and_then(Value::as_str) else {
                return Some(Err("`path` required".into()));
            };
            json!({"removed": app.remove_recent_session(path)})
        }
        "ui.language" => {
            let Some(tag) = p.get("language").and_then(Value::as_str) else {
                return Some(Ok(json!({"language": app.ui.language.id()})));
            };
            let Some(language) = crate::localization::Language::parse(tag) else {
                return Some(Err(format!("unknown language `{tag}` (en or pt-BR)")));
            };
            app.ui.language = language;
            json!({"language": language.id()})
        }
        "app.checkForUpdates" | "help.checkForUpdates" => {
            // A Nightly launch has no in-app updater, so say where its updates come from instead of
            // reporting a check that will never run.
            if !app.update_services_allowed() {
                let message = "SoundCraft Nightly is updated by ArtCraft Launcher; this build has no update check".to_owned();
                app.ui.status = message.clone();
                return Some(Err(message));
            }
            crate::updates_ui::check(app);
            json!({})
        }
        "view.bus_users" => return Some(show_bus_users(app, p)),
        "window.mix" => {
            app.ui.window = MainWindow::Mix;
            app.focus_mix = app.ui.mix_separate;
            json!({"window": "mix"})
        }
        "window.mix_separate" => {
            let v = toggle(&mut app.ui.mix_separate);
            app.focus_mix = app.ui.mix_separate;
            v
        }
        "window.edit" => {
            app.ui.window = MainWindow::Edit;
            json!({"window": "edit"})
        }
        "window.toggle_mix_edit" => {
            if app.ui.mix_separate {
                // Both are on screen: bring the Mix window forward instead.
                app.focus_mix = true;
            } else {
                app.ui.window = if app.ui.window == MainWindow::Edit { MainWindow::Mix } else { MainWindow::Edit };
            }
            json!({"window": app.ui.window})
        }
        "window.transport" => toggle(&mut app.ui.show_transport),
        "window.stem_separator" => toggle(&mut app.stem_window.open),
        "view.zoom_once" => {
            if p["value"].as_bool().unwrap_or(!app.edit_layout.zoom_once) {
                app.edit_layout.zoom_once = true;
            } else {
                app.cancel_zoom_once();
            }
            json!({"value": app.edit_layout.zoom_once})
        }
        "window.big_counter" => toggle(&mut app.ui.show_big_counter),
        "window.memory_locations" => toggle(&mut app.ui.show_memory_locations),
        "window.undo_history" => toggle(&mut app.ui.show_undo_history),
        "window.clip_list" | "window.clip_list_view" => toggle(&mut app.ui.show_clip_list),
        "window.track_list" => toggle(&mut app.ui.show_tracks_list),
        "window.narrow_mix" => toggle(&mut app.ui.narrow_mix),
        "window.session_info" => toggle(&mut app.ui.show_session_info),
        "window.audio_health" => {
            app.audio_health_report = None;
            toggle(&mut app.ui.show_audio_health)
        }
        "window.loudness" => toggle(&mut app.ui.show_loudness),
        "meter.loudness" | "meter.loudness_reset" | "meter.loudness_history" => {
            let Some(player) = &app.player else {
                return Some(Err(crate::localization::text("No live mix is available.").into()));
            };
            if id == "meter.loudness_reset" {
                player.reset_loudness();
            }
            if id == "meter.loudness_history" { json!(player.loudness_history()) } else { json!(player.loudness()) }
        }
        "window.about" => toggle(&mut app.ui.show_about),
        "window.midi_editor" | "window.midi_front" => {
            let was_open = app.ui.show_midi_editor;
            let result = if id == "window.midi_front" {
                app.ui.show_midi_editor = true;
                json!({"value": true})
            } else {
                toggle(&mut app.ui.show_midi_editor)
            };
            if !was_open && app.ui.show_midi_editor {
                app.clear_musical_editor_range();
            }
            result
        }
        "window.midi_back" => {
            app.ui.show_midi_editor = false;
            json!({})
        }
        "window.midi_editor_second" => {
            if !app.show_midi_editor_second {
                let selected = app.engine.session().edit.selected_clips.first().copied().or(app.midi.clip);
                let Some(clip) = selected else {
                    return Some(Err(crate::localization::text("Select a MIDI clip for the second editor.").into()));
                };
                app.midi_second = app.midi.clone();
                app.midi_second.selected.clear();
                app.midi_second.pinned = Some(clip);
                app.midi_second.clip = Some(clip);
                app.midi_second.visible_clips = vec![clip];
                app.show_midi_editor_second = true;
            } else {
                app.show_midi_editor_second = false;
            }
            json!({"value": app.show_midi_editor_second})
        }
        "window.midi_target_primary" => {
            app.midi.pinned = None;
            app.midi_second.pinned = app.midi_second.clip;
            json!({"target": "primary"})
        }
        "window.midi_target_second" => {
            let Some(clip) = app.midi.clip else {
                return Some(Err(crate::localization::text("Select a MIDI clip for the second editor.").into()));
            };
            app.midi.pinned = Some(clip);
            app.midi_second.pinned = None;
            json!({"target": "second"})
        }
        "transport.shuttle_first_two" => {
            let forward = p.get("forward").and_then(Value::as_bool).unwrap_or(true);
            let speed = p.get("speed").and_then(Value::as_f64).unwrap_or(1.0) as f32;
            return Some(app.shuttle_first_two(forward, speed));
        }
        "transport.shuttle_forward_half" => return Some(app.shuttle_first_two(true, 0.5)),
        "transport.shuttle_forward_normal" => return Some(app.shuttle_first_two(true, 1.0)),
        "transport.shuttle_forward_double" => return Some(app.shuttle_first_two(true, 2.0)),
        "transport.shuttle_reverse_half" => return Some(app.shuttle_first_two(false, 0.5)),
        "transport.shuttle_reverse_normal" => return Some(app.shuttle_first_two(false, 1.0)),
        "transport.shuttle_reverse_double" => return Some(app.shuttle_first_two(false, 2.0)),
        "window.automation" => toggle(&mut app.ui.show_automation),
        "window.clip_effects" | "window.clip_effects_dock" => toggle(&mut app.ui.show_clip_effects),
        "window.search" => toggle(&mut app.ui.show_search),
        "window.score" => {
            let was_open = app.ui.show_score;
            let result = toggle(&mut app.ui.show_score);
            if !was_open && app.ui.show_score {
                app.clear_musical_editor_range();
            }
            result
        }
        "window.beat_detective" => toggle(&mut app.ui.show_beat_detective),
        "window.tempo_ops" => toggle(&mut app.ui.show_tempo_ops),
        "window.time_ops" => toggle(&mut app.ui.show_time_ops),
        "window.midi_ops" => toggle(&mut app.ui.show_midi_ops),
        "window.rtp" => toggle(&mut app.ui.show_rtp),
        "window.playback_engine" => toggle(&mut app.ui.show_playback_engine),
        // The engine catalog already exposes this command. Handling it here keeps the menu,
        // control channel and scripted callers on the same public command id.
        "setup.preferences" => {
            let result = toggle(&mut app.ui.show_preferences);
            if !app.ui.show_preferences {
                app.preferences.discard_draft();
            }
            result
        }
        "window.io_setup" => toggle(&mut app.ui.show_io_setup),
        "window.shortcuts" => toggle(&mut app.ui.show_shortcuts),
        "window.color_palette" => toggle(&mut app.ui.show_color_palette),
        "window.disk_usage" => toggle(&mut app.ui.show_disk_usage),
        "window.system_usage" => toggle(&mut app.ui.show_system_usage),
        "window.task_manager" => toggle(&mut app.ui.show_task_manager),
        "window.metadata" => toggle(&mut app.ui.show_metadata),
        "window.event_list" => toggle(&mut app.ui.show_event_list),
        "window.transcript" => toggle(&mut app.transcript_window.open),
        "window.midi_keyboard" => toggle(&mut app.ui.show_midi_keyboard),
        "window.workspace" | "window.workspace_presets" | "window.workspace_sounds" | "window.workspace_front" => {
            if id != "window.workspace_front" {
                app.workspace_windows.set_preset_mode(id == "window.workspace_presets");
            } else {
                app.workspace_windows.raise();
            }
            app.ui.show_workspace = true;
            json!({"value": true})
        }
        "window.workspace_new" => {
            if app.ui.show_workspace {
                let id = app.workspace_windows.open_extra(app.ui.workspace_dir.clone());
                json!({"window": id})
            } else {
                app.workspace_windows.set_preset_mode(false);
                app.ui.show_workspace = true;
                json!({"window": 1})
            }
        }
        "window.workspace_close" => {
            app.ui.show_workspace = false;
            app.workspace_windows.close_all(app.player.as_ref());
            json!({"value": false})
        }
        "window.configurations" => toggle(&mut app.ui.show_configurations),
        "window.config_new"
        | "window.config_update"
        | "window.config_recall"
        | "window.config_import"
        | "window.layout_undo"
        | "window.layout_redo" => {
            return Some(crate::windows::configuration_command(app, id, p));
        }
        "window.arrange_tile_h" | "window.arrange_tile_v" => {
            if !app.ui.mix_separate {
                return Some(Err(crate::localization::text("Tiling requires separate Edit and Mix windows.").into()));
            }
            use crate::regular_windows::TileDirection;
            app.regular_tiling = Some(if id == "window.arrange_tile_h" { TileDirection::Horizontal } else { TileDirection::Vertical });
            json!({})
        }
        "window.arrange_tile" | "window.arrange_cascade" => {
            if let Err(error) = crate::docking::arrange(app) {
                app.ui.status = crate::localized_format!("Panel windows could not be arranged: {error}", error = error);
            }
            app.arrange_request = true;
            json!({})
        }
        "window.universe" => toggle(&mut app.ui.show_universe),
        "window.sketch" => toggle(&mut app.ui.show_sketch),
        "window.video" => toggle(&mut app.ui.show_video),
        "window.video_universe" => toggle(&mut app.ui.show_video_universe),
        "window.close" => {
            floating::close_foreground(app);
            json!({})
        }
        "window.hide_floating" => {
            app.stem_window.open = false;
            app.ui.show_transport = false;
            app.ui.show_big_counter = false;
            app.ui.show_memory_locations = false;
            app.ui.show_undo_history = false;
            app.ui.show_session_info = false;
            app.ui.show_audio_health = false;
            app.ui.show_loudness = false;
            app.ui.show_preferences = false;
            app.preferences.discard_draft();
            app.ui.show_automation = false;
            app.ui.plugin_windows.clear();
            app.ui.output_windows.clear();
            app.ui.send_windows.clear();
            if app.ui.audiosuite.take().is_some()
                && let Some(player) = &app.player
            {
                player.stop_offline_preview();
            }
            json!({})
        }
        "view.mix_section" => {
            let sec = p.get("section").and_then(Value::as_str).unwrap_or("");
            match sec {
                "all" => {
                    app.ui.mix_views =
                        ["inserts_ae", "inserts_fj", "sends_ae", "sends_fj", "io", "comments", "color"].iter().map(ToString::to_string).collect()
                }
                "minimal" => app.ui.mix_views.clear(),
                "" => return Some(Err("`section` required".into())),
                s => {
                    if app.ui.mix_views.iter().any(|v| v == s) {
                        app.ui.mix_views.retain(|v| v != s);
                    } else {
                        app.ui.mix_views.push(s.to_string());
                    }
                }
            }
            json!({"mix_views": app.ui.mix_views})
        }
        "view.scroll_into_view" => {
            // `track` (id or name), else the first selected track: the palette passes no params.
            let track = match soundcraft_engine::cmd::track_param(&app.engine, id, p, "track") {
                Ok(Some(t)) => t,
                Ok(None) => match app.engine.session().edit.selected_tracks.first() {
                    Some(t) => *t,
                    None => return Some(Err("view.scroll_into_view: pass `track` or select a track".into())),
                },
                Err(e) => return Some(Err(e.to_string())),
            };
            app.edit_scroll_into_view = Some(track);
            app.mix_scroll_into_view = Some(track);
            json!({"track": track.0})
        }
        "ui.new_tracks_dialog" => {
            return Some(Err("ui.new_tracks_dialog opens a dialog from the menu only; call track.new with parameters".into()));
        }
        "ui.bounce_dialog" => {
            return Some(Err("ui.bounce_dialog opens a dialog from the menu only; call file.bounce_mix with a path".into()));
        }
        "ui.theme" => {
            let Some(mode) = p.get("mode").and_then(Value::as_str) else {
                return Some(Ok(json!({"mode": app.ui.theme.id()})));
            };
            let Some(mode) = crate::theme::ThemeMode::parse(mode) else {
                return Some(Err(format!("unknown theme `{mode}` (system, light or dark)")));
            };
            app.ui.theme = mode;
            json!({"mode": mode.id()})
        }
        "ui.reduce_visual_effects" => {
            let Some(mode) = p.get("mode").and_then(Value::as_str) else {
                return Some(Ok(json!({"mode": app.ui.reduce_visual_effects.id()})));
            };
            let Some(mode) = crate::preferences::ReduceVisualEffects::parse(mode) else {
                return Some(Err(format!("unknown visual-effects mode `{mode}` (never, playback or always)")));
            };
            app.ui.reduce_visual_effects = mode;
            json!({"mode": mode.id()})
        }
        "ui.undo_levels" => {
            if let Some(levels) = p.get("levels").and_then(Value::as_u64) {
                app.ui.undo_levels = usize::try_from(levels).unwrap_or(64).clamp(1, 64);
                app.engine.set_history_limit(app.ui.undo_levels);
            }
            json!({"levels": app.ui.undo_levels})
        }
        "ui.score_entry" => {
            let was_enabled = app.ui.score_entry.audition;
            let result = app.ui.score_entry.command(p);
            if was_enabled
                && !app.ui.score_entry.audition
                && let Some(player) = &app.player
            {
                player.stop_note_audition();
            }
            return Some(result);
        }
        "ui.auto_name_separated_clips" => {
            if let Some(value) = p.get("value") {
                let Some(value) = value.as_bool() else {
                    return Some(Err("`value` must be boolean".into()));
                };
                app.ui.auto_name_separated_clips = value;
            }
            json!({"value": app.ui.auto_name_separated_clips})
        }
        "ui.auto_name_memory_locations" => {
            if let Some(value) = p.get("value") {
                let Some(value) = value.as_bool() else {
                    return Some(Err("`value` must be boolean".into()));
                };
                if app.ui.auto_name_memory_locations != value {
                    app.ui.auto_name_memory_locations = value;
                    app.recent_changed = true;
                }
            }
            json!({"value": app.ui.auto_name_memory_locations})
        }
        "ui.auto_marker_color" => {
            if let Some(value) = p.get("value") {
                let Some(value) = value.as_bool() else {
                    return Some(Err("`value` must be boolean".into()));
                };
                if app.ui.auto_marker_color != value {
                    app.ui.auto_marker_color = value;
                    app.recent_changed = true;
                }
            }
            json!({"value": app.ui.auto_marker_color})
        }
        "ui.clip_gain_nudge" => {
            if let Some(value) = p.get("step_db") {
                let Some(step) = value.as_f64().filter(|step| step.is_finite() && *step > 0.0) else {
                    return Some(Err("`step_db` must be positive and finite".into()));
                };
                if app.ui.clip_gain_nudge_db != step {
                    app.ui.clip_gain_nudge_db = step;
                    app.recent_changed = true;
                }
            }
            json!({"step_db": app.ui.clip_gain_nudge_db})
        }
        "ui.audio_clip_double_click" => {
            if let Some(action) = p.get("action") {
                let Ok(action) = serde_json::from_value::<crate::preferences::AudioClipDoubleClick>(action.clone()) else {
                    return Some(Err("`action` must be select, name_dialog, or clip_effects".into()));
                };
                if app.ui.audio_clip_double_click != action {
                    app.ui.audio_clip_double_click = action;
                    app.recent_changed = true;
                }
            }
            json!({"action": app.ui.audio_clip_double_click})
        }
        "ui.new_tracks_tick_timebase" => {
            if let Some(value) = p.get("value") {
                let Some(value) = value.as_bool() else {
                    return Some(Err("`value` must be boolean".into()));
                };
                if app.ui.new_tracks_tick_timebase != value {
                    app.ui.new_tracks_tick_timebase = value;
                    app.recent_changed = true;
                }
            }
            json!({"value": app.ui.new_tracks_tick_timebase})
        }
        "ui.new_audio_tracks_elastic" => {
            if let Some(algorithm) = p.get("algorithm") {
                let Some(algorithm) = algorithm.as_str().filter(|id| soundcraft_engine::feature_names::ELASTIC_ALGORITHMS.contains(id)) else {
                    return Some(Err("choose a supported Elastic Audio algorithm".into()));
                };
                if app.ui.new_audio_tracks_elastic != algorithm {
                    app.ui.new_audio_tracks_elastic = algorithm.to_owned();
                    app.recent_changed = true;
                }
            }
            json!({"algorithm": app.ui.new_audio_tracks_elastic})
        }
        "ui.new_playlists_at_top" => {
            if let Some(value) = p.get("value") {
                let Some(value) = value.as_bool() else {
                    return Some(Err("`value` must be boolean".into()));
                };
                if app.ui.new_playlists_at_top != value {
                    app.ui.new_playlists_at_top = value;
                    app.recent_changed = true;
                }
            }
            json!({"value": app.ui.new_playlists_at_top})
        }
        "ui.auto_click_track" => {
            if let Some(value) = p.get("value") {
                let Some(value) = value.as_bool() else {
                    return Some(Err("`value` must be a boolean".into()));
                };
                if app.ui.auto_click_track != value {
                    app.ui.auto_click_track = value;
                    app.recent_changed = true;
                }
            }
            json!({"value": app.ui.auto_click_track})
        }
        "ui.session_checkpoints" => return Some(set_session_checkpoints(app, p)),
        "ui.session_launcher" => return Some(set_session_launcher(app, p)),

        "ui.sends_default" => {
            // No `level` reads the value back; a `level` that is not a string is an error, so
            // `{"level": 0}` cannot look like it set 0 dB while changing nothing.
            let level = match p.get("level") {
                None => return Some(Ok(json!({"level": app.ui.sends_default.id()}))),
                Some(Value::String(level)) => level.as_str(),
                Some(other) => return Some(Err(format!("send default must be the string \"-inf\" or \"0\", not {other}"))),
            };
            let Some(level) = crate::preferences::SendsDefault::parse(level) else {
                return Some(Err(format!("unknown send default `{level}` (-inf or 0)")));
            };
            app.ui.sends_default = level;
            json!({"level": level.id()})
        }
        "ui.zoom_toggle_settings" => {
            let settings = &mut app.ui.zoom_toggle;
            let mut next = *settings;
            for (key, value) in [
                ("last_scale", &mut next.last_scale),
                ("collapse_range", &mut next.collapse_range),
                ("waveforms_and_notes", &mut next.waveforms_and_notes),
                ("separate_grid", &mut next.separate_grid),
                ("follow_selection", &mut next.follow_selection),
            ] {
                if let Some(input) = p.get(key) {
                    let Some(flag) = input.as_bool() else {
                        return Some(Err(format!("{key} must be a boolean")));
                    };
                    *value = flag;
                }
            }
            *settings = next;
            json!(next)
        }
        "automation.latch_prime" => return Some(app.latch_prime_command(p)),
        "automation.release_latched" => return Some(app.release_latched_automation(p)),
        "automation.preview" => return Some(app.automation_preview_command(p)),
        "automation.mute_hold" => return Some(app.mute_hold_command(p)),
        "automation.write_back_to_punch" => return Some(app.write_back_to_punch()),
        "automation.write_to_end_on_stop" => return Some(app.write_to_end_command(p)),
        "ui.save_logs" => return Some(save_logs(app, p)),
        "ui.set" => return Some(set_ui_state(app, p)),
        _ => return None,
    };
    Some(Ok(r))
}

fn set_ui_state(app: &mut SoundApp, patch: &Value) -> Result<Value, String> {
    let mut current = serde_json::to_value(&app.ui).map_err(|error| error.to_string())?;
    if let (Some(current), Some(patch)) = (current.as_object_mut(), patch.as_object()) {
        current.extend(patch.iter().map(|(key, value)| (key.clone(), value.clone())));
    }
    let mut next: crate::UiState = serde_json::from_value(current).map_err(|error| format!("bad ui state: {error}"))?;
    if !crate::edit_window::PINNED_AREA_HEIGHTS.contains(&next.pinned_area_fixed_height) {
        return Err("pinned_area_fixed_height must be 16 to 4096 points".into());
    }
    if app.ui.pinned_area_auto_fit && !next.pinned_area_auto_fit && patch.get("pinned_area_fixed_height").is_none() {
        let height = app.edit_layout.pinned_bottom - app.edit_layout.timeline[1];
        if crate::edit_window::PINNED_AREA_HEIGHTS.contains(&height) {
            next.pinned_area_fixed_height = height;
        }
    }
    if next.automation_match_ms > crate::preferences::MAX_AUTOMATION_MATCH_MS {
        return Err(format!("automation_match_ms must be 0 to {}", crate::preferences::MAX_AUTOMATION_MATCH_MS));
    }
    if !(1..=crate::preferences::MAX_CONTROLLER_PENCIL_MS).contains(&next.midi_controller_pencil_ms) {
        return Err(format!("midi_controller_pencil_ms must be 1 to {}", crate::preferences::MAX_CONTROLLER_PENCIL_MS));
    }
    if !(1..=86_400).contains(&next.edit_length_seconds) {
        return Err("edit_length_seconds must be 1 to 86400".into());
    }
    if !(0.0..=100.0).contains(&next.automation_thin_tolerance) {
        return Err("automation_thin_tolerance must be 0 to 100 dB".into());
    }
    if !next.renderer_monitor_default.is_valid() {
        return Err("monitor trim values must be between -24 and 12 dB".into());
    }
    if !next.renderer_monitor_presets.iter().all(|(name, profile)| soundcraft_model::renderer_monitor::Preset::valid_name(name) && profile.is_valid())
    {
        return Err("renderer presets require a name and valid monitor trim".into());
    }
    crate::docking::validate(&next.docking).and_then(|()| crate::docking::validate_mix(&next.mix_docking))?;

    let closed_preferences = app.ui.show_preferences && !next.show_preferences;
    let opened_editor = (!app.ui.show_midi_editor && next.show_midi_editor) || (!app.ui.show_score && next.show_score);
    app.recent_changed |= app.ui.midi_controller_pencil_ms != next.midi_controller_pencil_ms
        || app.ui.clear_range_on_musical_editor_open != next.clear_range_on_musical_editor_open
        || app.ui.favorite_plugins != next.favorite_plugins
        || app.ui.insert_default_presets != next.insert_default_presets
        || app.ui.plugin_menu_organization != next.plugin_menu_organization
        || app.ui.show_send_assignment_meter != next.show_send_assignment_meter
        || app.ui.renderer_monitor_default != next.renderer_monitor_default
        || app.ui.renderer_monitor_presets != next.renderer_monitor_presets
        || app.ui.default_eq != next.default_eq
        || app.ui.default_dynamics != next.default_dynamics
        || app.ui.group_link_presets != next.group_link_presets
        || app.ui.absolute_group_pan != next.absolute_group_pan
        || app.ui.delay_time_mode != next.delay_time_mode
        || app.ui.pinned_area_auto_fit != next.pinned_area_auto_fit
        || app.ui.pinned_area_fixed_height != next.pinned_area_fixed_height;
    if app.ui.edit_selection_follows_clip_list != next.edit_selection_follows_clip_list {
        app.clip_list_selection = None;
        app.recent_changed = true;
    }
    crate::docking::cancel_replaced_state(app, &next);
    app.engine.set_preserve_preamp_gains_on_open(next.preserve_preamp_gains_on_open);
    app.recent_changed |= app.ui.preserve_preamp_gains_on_open != next.preserve_preamp_gains_on_open
        || app.ui.console_monitor_indicators != next.console_monitor_indicators
        || app.ui.mute_armed_while_stopped != next.mute_armed_while_stopped
        || app.ui.noise_burst_protection != next.noise_burst_protection;
    let was_allowed = app.automation_recording_allowed();
    app.ui = next;

    if opened_editor {
        app.clear_musical_editor_range();
    }
    let allowed = app.automation_recording_allowed();
    if was_allowed != allowed {
        app.reset_record_automation_span();
        if allowed {
            app.clamp_latch_punch_to_playhead(app.engine.transport.position);
        }
    }
    if !app.ui.allow_latch_prime_in_stop {
        app.clear_latch_primes();
    }
    app.ui.undo_levels = app.ui.undo_levels.clamp(1, 64);
    app.engine.set_history_limit(app.ui.undo_levels);
    // The list is newest first, so this keeps the newest, as `recent::note` does.
    app.ui.recent_sessions.truncate(crate::dialogs::recent::MAX_RECENT);
    if closed_preferences {
        app.preferences.discard_draft();
    }
    Ok(json!({"ui": app.ui}))
}

/// Parity including UI-layer commands.
pub fn parity() -> Value {
    let extra = ui_aliases();
    catalog::parity_with(&extra)
}

fn save_logs(app: &mut SoundApp, params: &Value) -> Result<Value, String> {
    use std::path::{Path, PathBuf};
    let service = app.services.save_logs.as_ref().ok_or_else(|| crate::localization::text("Saving logs is not available here.").to_owned())?;
    let path = match params.get("path") {
        Some(value) => PathBuf::from(value.as_str().filter(|path| !path.is_empty()).ok_or_else(|| crate::localization::text("Choose a file path."))?),
        None => {
            let pick = app.services.pick_save.as_ref().ok_or_else(|| crate::localization::text("Choose a file path.").to_owned())?;
            let Some(path) = pick("ui.save_logs", Path::new("SoundCraft Logs.zip")) else { return Ok(json!({"saved": false})) };
            path
        }
    };
    let files = service(&path)?;
    app.ui.status = crate::localized_format!("Saved diagnostic logs to {path}", path = path.display());
    Ok(json!({"saved": true, "path": path, "files": files}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Services, SoundApp};

    #[test]
    fn color_loop_takes_is_a_keyboard_operable_options_checkbox() {
        use egui::accesskit::Toggled;
        use egui_kittest::{
            Harness,
            kittest::{NodeT, Queryable},
        };

        let app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
        let mut harness = Harness::builder()
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, true);
            })
            .with_size(egui::vec2(1_100.0, 800.0))
            .build_ui_state(|ui, app: &mut SoundApp| menu_bar(app, ui), app);
        let label = "Color Loop Takes";
        harness.get_by_label("Options").click();
        harness.run_steps(3);
        let option = harness.get_by_role_and_label(egui::Role::CheckBox, label);
        assert_eq!(option.accesskit_node().toggled(), Some(Toggled::False));
        option.focus();
        harness.run_steps(2);
        harness.key_press(egui::Key::Space);
        harness.run_steps(3);
        assert!(harness.state().engine.session().edit.flag("options.color_loop_takes"));
        harness.get_by_label("Options").click();
        harness.run_steps(3);
        assert_eq!(harness.get_by_role_and_label(egui::Role::CheckBox, label).accesskit_node().toggled(), Some(Toggled::True));
    }

    /// Preferences menu entries follow transport safety and the modal window locks every menu.
    #[test]
    fn preferences_menu_state_tracks_transport_and_modality() {
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
        assert!(item_state(&app, "Setup > Preferences...", Some("setup.preferences")).0);

        app.engine.transport.playing = true;
        assert!(!item_state(&app, "Setup > Preferences...", Some("setup.preferences")).0);
        app.engine.transport.playing = false;
        app.engine.transport.recording = true;
        assert!(!item_state(&app, "Setup > Preferences...", Some("setup.preferences")).0);

        app.engine.transport.recording = false;
        app.ui.show_preferences = true;
        assert!(!item_state(&app, "Setup > Preferences...", Some("setup.preferences")).0);
        assert!(!item_state(&app, "Window > About", Some("window.about")).0);
        assert!(!item_state(&app, "File > Save Session", Some("session.save")).0);
    }

    /// A Nightly launch has no in-app updater: the command says where its updates come from instead
    /// of reporting a check that can never run, whichever surface (menu, palette, automation) sent it.
    #[test]
    fn a_nightly_launch_refuses_the_update_check_command() {
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
        // Stable, the tests' launch identity, still queues the check.
        assert!(app.run("app.checkForUpdates", json!({})).is_ok());

        app.set_update_services_for_test(false);
        let refused = app.run("app.checkForUpdates", json!({}));
        let message = refused.unwrap_err();
        assert!(message.contains("ArtCraft Launcher"), "unexpected refusal: {message}");
        assert_eq!(app.ui.status, message);
        assert!(app.run("help.checkForUpdates", json!({})).is_err());
    }

    /// Re-selecting Preferences through either menu keeps its modal window open.
    #[test]
    fn preferences_menu_always_opens_instead_of_toggling() {
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
        invoke_menu(&mut app, "setup.preferences", "Setup > Preferences...");
        assert!(app.ui.show_preferences);
        invoke_menu(&mut app, "setup.preferences", "Setup > Preferences...");
        assert!(app.ui.show_preferences);
    }

    #[test]
    fn opening_musical_editors_can_collapse_the_edit_range_without_changing_clips() {
        use soundcraft_time::Range;

        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
        app.run("track.new", json!({"name": "Notes", "kind": "midi"})).unwrap();
        let clip = app.run("midi.new_clip", json!({"track": "Notes", "start": 1_000, "end": 13_000})).unwrap()["clip"].as_u64().unwrap();
        app.run("midi.note_add", json!({"clip": clip, "pitch": 60, "start_ticks": 20, "length_ticks": 80})).unwrap();
        let id = soundcraft_model::ClipId(clip);
        let notes_before = app.engine.session().find_clip(id).unwrap().1.content.clone();
        let range = Range::new(5_000, 10_000);
        for (open, close) in
            [("window.midi_editor", "window.midi_editor"), ("window.midi_front", "window.midi_back"), ("window.score", "window.score")]
        {
            app.run(close, json!({"value": false})).unwrap();
            for enabled in [false, true] {
                app.run("ui.set", json!({"clear_range_on_musical_editor_open": enabled})).unwrap();
                let edit = &mut app.engine.session_mut().edit;
                edit.link_timeline_edit = false;
                edit.timeline_selection = Range::new(30_000, 40_000);
                edit.selection = range;
                edit.selected_clips = vec![id];
                app.run(open, json!({"value": true})).unwrap();
                let edit = &app.engine.session().edit;
                assert_eq!(edit.selection, if enabled { Range::point(range.start) } else { range });
                assert_eq!(edit.timeline_selection, Range::new(30_000, 40_000));
                assert_eq!(edit.selected_clips, [id]);
                assert_eq!(app.engine.session().find_clip(id).unwrap().1.content, notes_before);
                app.engine.session_mut().edit.selection = range;
                app.run(open, json!({"value": true})).unwrap();
                assert_eq!(app.engine.session().edit.selection, range, "refocusing an open editor keeps the new range");
                app.run(close, json!({"value": false})).unwrap();
            }
        }
    }

    /// Generic UI-state updates clamp and immediately synchronize the engine history limit.
    #[test]
    fn ui_set_synchronizes_undo_levels_immediately() {
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());

        let result = app.run("ui.set", json!({"undo_levels": 0})).unwrap();
        assert_eq!(result["ui"]["undo_levels"], 1);
        assert_eq!((app.ui.undo_levels, app.engine.history_limit), (1, 1));

        let result = app.run("ui.set", json!({"undo_levels": 100})).unwrap();
        assert_eq!(result["ui"]["undo_levels"], 64);
        assert_eq!((app.ui.undo_levels, app.engine.history_limit), (64, 64));
    }

    /// The Sends Default to preference reads back, takes -inf or 0, and rejects anything else.
    #[test]
    fn sends_default_sets_reads_and_rejects_unknown_levels() {
        use crate::preferences::SendsDefault;
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
        assert_eq!(app.run("ui.sends_default", json!({})).unwrap(), json!({"level": "-inf"}));
        assert_eq!(app.run("ui.sends_default", json!({"level": "0"})).unwrap(), json!({"level": "0"}));
        assert_eq!(app.ui.sends_default, SendsDefault::Unity);
        assert!(app.run("ui.sends_default", json!({"level": "-6"})).is_err());
        assert_eq!(app.ui.sends_default, SendsDefault::Unity, "a rejected level changes nothing");
        assert_eq!(app.run("ui.sends_default", json!({"level": "-inf"})).unwrap(), json!({"level": "-inf"}));
        assert_eq!(app.ui.sends_default, SendsDefault::NegativeInfinity, "switching back to −∞ dB works");
        assert!(!app.engine.is_dirty(), "a preference is not a document edit");
    }

    /// A `level` that is present but not a string is an error, not a read-back: `{"level": 0}` must
    /// not look like it set 0 dB while changing nothing.
    #[test]
    fn sends_default_rejects_a_non_string_level() {
        use crate::preferences::SendsDefault;
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
        for bad in [json!(0), json!(null), json!(false), json!(["0"])] {
            assert!(app.run("ui.sends_default", json!({"level": bad})).is_err(), "{bad} accepted");
            assert_eq!(app.ui.sends_default, SendsDefault::NegativeInfinity, "{bad} changed the setting");
        }
    }

    /// `ui.set` takes the same `-inf` and `0` as `ui.sends_default`, and a bad value changes nothing.
    #[test]
    fn ui_set_takes_the_same_sends_default_levels() {
        use crate::preferences::SendsDefault;
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
        let result = app.run("ui.set", json!({"sends_default": "0"})).unwrap();
        assert_eq!((result["ui"]["sends_default"].clone(), app.ui.sends_default), (json!("0"), SendsDefault::Unity));
        let result = app.run("ui.set", json!({"sends_default": "-inf"})).unwrap();
        assert_eq!((result["ui"]["sends_default"].clone(), app.ui.sends_default), (json!("-inf"), SendsDefault::NegativeInfinity));
        app.run("ui.set", json!({"sends_default": "0"})).unwrap();
        for bad in [json!("unity"), json!("-6"), json!(0)] {
            assert!(app.run("ui.set", json!({"sends_default": bad})).is_err(), "{bad} accepted");
            assert_eq!(app.ui.sends_default, SendsDefault::Unity, "{bad} changed the setting");
        }
    }

    fn recent_paths(count: usize) -> Vec<String> {
        (0..count).map(|i| format!("{i}.scraft")).collect()
    }

    /// `ui.set` keeps the newest `MAX_RECENT` recent sessions, in order, and answers with that list.
    #[test]
    fn ui_set_keeps_at_most_ten_recent_sessions() {
        use crate::dialogs::recent::MAX_RECENT;
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
        for count in [MAX_RECENT + 1, 1000] {
            let result = app.run("ui.set", json!({"recent_sessions": recent_paths(count)})).unwrap();
            assert_eq!(app.ui.recent_sessions, recent_paths(MAX_RECENT), "{count} entries: the first ten, in order");
            assert_eq!(result["ui"]["recent_sessions"], json!(recent_paths(MAX_RECENT)), "{count} entries: the answer shows the kept list");
        }
    }

    /// A list within the limit, an empty one included, is stored as given.
    #[test]
    fn ui_set_leaves_a_recent_list_within_the_limit_alone() {
        use crate::dialogs::recent::MAX_RECENT;
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
        for count in [MAX_RECENT, MAX_RECENT - 1, 1, 0] {
            let result = app.run("ui.set", json!({"recent_sessions": recent_paths(count)})).unwrap();
            assert_eq!(app.ui.recent_sessions, recent_paths(count), "{count} entries");
            assert_eq!(result["ui"]["recent_sessions"], json!(recent_paths(count)), "{count} entries");
        }
    }

    /// Capping the list does not drop the other fields of the same call.
    #[test]
    fn ui_set_applies_other_fields_beside_a_capped_recent_list() {
        use crate::dialogs::recent::MAX_RECENT;
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
        let result = app.run("ui.set", json!({"recent_sessions": recent_paths(25), "undo_levels": 7})).unwrap();
        assert_eq!((app.ui.recent_sessions.len(), app.ui.undo_levels, app.engine.history_limit), (MAX_RECENT, 7, 7));
        assert_eq!(result["ui"]["undo_levels"], 7);
        // A call that does not name the list leaves it as it was.
        app.run("ui.set", json!({"undo_levels": 9})).unwrap();
        assert_eq!(app.ui.recent_sessions, recent_paths(MAX_RECENT));
    }

    /// A list that is not an array of strings is refused, however long, and nothing changes.
    #[test]
    fn ui_set_refuses_a_recent_list_of_the_wrong_type() {
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
        app.run("ui.set", json!({"recent_sessions": recent_paths(3), "undo_levels": 7})).unwrap();
        let numbers: Vec<u32> = (0..25).collect();
        for bad in [json!("a.scraft"), json!(5), json!(null), json!({"0": "a.scraft"}), json!(["a.scraft", 5]), json!(numbers)] {
            let error = app.run("ui.set", json!({"recent_sessions": bad, "undo_levels": 20})).unwrap_err();
            assert!(error.starts_with("bad ui state"), "{bad}: {error}");
            assert_eq!((app.ui.recent_sessions.clone(), app.ui.undo_levels), (recent_paths(3), 7), "{bad} changed the state");
        }
    }

    #[test]
    fn mix_view_aliases_are_allocated_once() {
        let first = ui_aliases();
        let second = ui_aliases();
        let prefix = "View > Mix Window Views > ";
        let mut paths = std::collections::BTreeSet::new();
        for (path, command) in first.iter().filter(|(path, _)| path.starts_with(prefix)) {
            let (other, _) = second.iter().find(|(candidate, _)| candidate == path).unwrap();
            assert!(std::ptr::eq(*path, *other));
            assert_eq!(*command, "view.mix_section");
            assert!(paths.insert(*path), "duplicate alias {path}");
        }
        assert!(paths.contains("View > Mix Window Views > All"));
        assert!(paths.contains("View > Mix Window Views > Mic Preamps"));
    }

    #[test]
    fn programmatic_dialog_commands_stay_closed_and_the_menu_opens_them() {
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
        let err = app.run("ui.new_tracks_dialog", json!({})).unwrap_err();
        assert!(err.contains("track.new"), "{err}");
        let err = app.run("ui.bounce_dialog", json!({})).unwrap_err();
        assert!(err.contains("file.bounce_mix"), "{err}");
        assert!(app.dialogs.open_name().is_none());

        invoke_menu(&mut app, "ui.new_tracks_dialog", "Track > New...");
        assert_eq!(app.dialogs.open_name(), Some("new_tracks"));
        app.dialogs.open = None;
        invoke_menu(&mut app, "ui.bounce_dialog", "File > Bounce Mix...");
        assert_eq!(app.dialogs.open_name(), Some("bounce"));
    }

    #[test]
    fn save_asks_for_a_path_until_the_session_has_one() {
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
        invoke_menu(&mut app, "session.save", "File > Save Session");
        assert!(matches!(&app.dialogs.open, Some(crate::dialogs::Dialog::PathPrompt { cmd, .. }) if cmd == "session.save_as"));
        app.dialogs.open = None;
        assert!(invoke_shortcut_dialog(&mut app, "session.save"));
        app.dialogs.open = None;

        let dir = std::env::temp_dir().join(format!("soundcraft-save-{}", std::process::id()));
        let path = dir.join("Song.scraft");
        app.run("session.save_as", json!({"path": path.to_string_lossy()})).unwrap();
        app.run("track.new", json!({})).unwrap();
        assert!(!invoke_shortcut_dialog(&mut app, "session.save"));
        invoke_menu(&mut app, "session.save", "File > Save Session");
        assert!(app.dialogs.open.is_none());
        assert!(!app.engine.is_dirty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn track_instrument_menu_targets_the_selected_instrument_track() {
        let mut e = soundcraft_engine::Engine::default();
        let audio = e.execute("track.new", &json!({"kind": "audio"})).unwrap()["tracks"][0].as_u64().unwrap();
        assert_eq!(instrument_track(e.session()), None);
        let inst = e.execute("track.new", &json!({"kind": "instrument"})).unwrap()["tracks"][0].as_u64().unwrap();
        e.execute("edit.select", &json!({"tracks": [audio]})).unwrap();
        assert_eq!(instrument_track(e.session()), None, "an audio track has no instrument");
        e.execute("edit.select", &json!({"tracks": [audio, inst]})).unwrap();
        assert_eq!(instrument_track(e.session()).map(|t| t.0), Some(inst));
    }

    #[test]
    fn audiosuite_sci_fi_opens_the_ring_modulator() {
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
        invoke_menu(&mut app, "audiosuite.process", "AudioSuite > Modulation > Sci-Fi");
        assert_eq!(app.ui.audiosuite.as_deref(), Some("ring_mod"));
        let info = soundcraft_dsp::plugin_info("ring_mod").unwrap();
        assert!(info.audiosuite && info.category == soundcraft_dsp::Category::Modulation);
    }

    #[test]
    fn offline_menu_uses_own_names_and_keeps_legacy_dispatch() {
        for (path, process) in AUDIOSUITE {
            assert_eq!(command_for_path(path, &ui_aliases()).as_deref(), Some("audiosuite.process"));
            assert_eq!(params_for(path, "audiosuite.process")["process"], *process);
            if DEFERRED_LABELS.contains(path) {
                continue;
            }
            if let Some(info) = soundcraft_dsp::plugin_info(process) {
                assert_eq!(display_menu_label(path, "ignored"), info.name);
            }
        }
        let tree = tree();
        let offline = tree.iter().find(|node| node.path == "AudioSuite").unwrap();
        assert_eq!(offline.label, "AudioSuite");
        let dynamics = offline.children.iter().find(|node| node.path == "AudioSuite > Dynamics").unwrap();
        assert_eq!(dynamics.children.iter().filter(|node| node.label == "Compressor/Limiter").count(), 1);
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
        let command = command_for_path("Event > Beat Detective", &ui_aliases()).unwrap();
        invoke_menu(&mut app, &command, "Event > Beat Detective");
        assert!(app.ui.show_beat_detective);
        for (path, expected) in [
            ("AudioSuite > Pitch Shift > Vari-Fi", "Speed Ramp"),
            ("AudioSuite > Harmonic > Lo-Fi", "Bit Crusher"),
            ("Track > ARA Plugins > Melodyne", "No ARA plug-ins"),
            ("Options > Activate HEAT", "Activate Analog Saturation"),
        ] {
            assert_eq!(display_menu_label(path, path.rsplit(" > ").next().unwrap()), expected);
        }
    }

    /// Leaves deferred to RFC-0029 keep the catalog's own name in the menu, next to the processor
    /// that implements them: the rename waits, and no catalog item is dropped in the meantime.
    #[test]
    fn deferred_leaves_keep_their_catalog_names() {
        fn labels<'a>(nodes: &'a [MenuNode], path: &str) -> Vec<&'a str> {
            for node in nodes {
                if node.path == path {
                    return node.children.iter().map(|child| child.label.as_str()).collect();
                }
                let found = labels(&node.children, path);
                if !found.is_empty() {
                    return found;
                }
            }
            Vec::new()
        }
        let tree = tree();
        let pitch_shift = labels(&tree, "AudioSuite > Pitch Shift");
        assert!(pitch_shift.contains(&"Pitch Shift"), "{pitch_shift:?}");
        assert!(pitch_shift.contains(&"Pitch Shift Legacy"), "{pitch_shift:?}");
        assert!(pitch_shift.contains(&"Time Stretch"), "the Time Shift item keeps our processor name: {pitch_shift:?}");
        let other = labels(&tree, "AudioSuite > Other");
        assert!(other.contains(&"Time Compression Expansion"), "{other:?}");
        for path in DEFERRED_LABELS {
            assert!(AUDIOSUITE.iter().any(|(key, _)| key == path), "{path}");
            assert_eq!(display_menu_label(path, "kept"), "kept", "{path}");
        }
    }

    fn retired_feature_label(label: &str) -> Option<&'static str> {
        let lower = label.to_lowercase();
        [
            "beat detective",
            "x-form",
            "ableton link",
            "pro tools search",
            "pro tools projects",
            "melodyne",
            "heat",
            "eq3",
            "bf-76",
            "dyn3",
            "maxim",
            "pitch ii",
            "vari-fi",
            "d-verb",
            "mod delay iii",
            "sci-fi",
            "eleven lite",
            "lo-fi",
            "recti-fi",
            "sansamp psa-1",
        ]
        .into_iter()
        // Whole labels or words: Maximizer is our processor, not the retired Maxim name.
        .find(|retired| {
            lower.match_indices(retired).any(|(start, token)| {
                let before = lower[..start].chars().next_back();
                let after = lower[start + token.len()..].chars().next();
                before.is_none_or(|c| !c.is_alphanumeric()) && after.is_none_or(|c| !c.is_alphanumeric())
            })
        })
    }

    #[test]
    fn retired_labels_stay_out_of_rendered_menus_and_public_registries() {
        fn check(nodes: &[MenuNode]) {
            for node in nodes {
                assert_eq!(retired_feature_label(&node.label), None, "{}: {}", node.path, node.label);
                check(&node.children);
            }
        }
        check(&tree());
        for (_, label, _, _) in UI_COMMANDS {
            assert_eq!(retired_feature_label(label), None, "UI command: {label}");
        }
        for command in soundcraft_engine::cmd::command_specs() {
            assert_eq!(retired_feature_label(command.label), None, "{}: {}", command.id, command.label);
        }
        for plugin in soundcraft_dsp::plugins() {
            assert_eq!(retired_feature_label(plugin.name), None, "{}: {}", plugin.id, plugin.name);
            assert_eq!(retired_feature_label(plugin.short_name), None, "{}: {}", plugin.id, plugin.short_name);
        }
        // The guard only checks built-in display values. Paths, processor ids and user text stay unchanged.
        assert!(AUDIOSUITE.iter().any(|(path, _)| *path == "AudioSuite > Harmonic > Lo-Fi"));
        assert!(soundcraft_dsp::plugin_info("lofi").is_some());
        assert_eq!(soundcraft_engine::feature_names::display_label("A future descriptive feature"), "A future descriptive feature");
    }

    /// A placeholder keeps the incumbent's catalog place with an honest label, and is never
    /// interactive: `item_state` refuses it however enabled its command would be.
    #[test]
    fn feature_placeholders_stay_disabled_with_honest_labels() {
        fn leaf<'a>(nodes: &'a [MenuNode], path: &str) -> Option<&'a MenuNode> {
            for node in nodes {
                if node.path == path && node.children.is_empty() {
                    return Some(node);
                }
                if let Some(found) = leaf(&node.children, path) {
                    return Some(found);
                }
            }
            None
        }
        let app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
        let tree = tree();
        for (path, label) in [
            ("View > Transport > Ableton Link", "Tempo Sync"),
            ("Track > ARA Plugins > Melodyne", "No ARA plug-ins"),
            ("Clip > ARA Plugins > Melodyne", "No ARA plug-ins"),
        ] {
            assert!(catalog::is_placeholder(path), "{path} is not listed as a placeholder");
            let node = leaf(&tree, path).unwrap_or_else(|| panic!("placeholder missing from the menu: {path}"));
            assert_eq!(node.label, label, "{path}");
            let id = command_for_path(path, &ui_aliases());
            assert!(!item_state(&app, path, id.as_deref()).0, "{path} must stay disabled");
        }
        // The flag command behind Tempo Sync is still registered (ids stay), only its menu item is a
        // placeholder: nothing claims a synchronization protocol we do not implement.
        assert!(soundcraft_engine::find_command("view.transport_ableton_link").is_some());
    }

    #[test]
    fn the_instrument_monitoring_menu_saves_the_follow_selection_choice() {
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
        let path = "Options > Monitor MIDI on Selected Instrument";
        let command = command_for_path(path, &ui_aliases()).unwrap();
        assert_eq!(item_state(&app, path, Some(&command)), (true, false));
        invoke_menu(&mut app, &command, path);
        assert_eq!(item_state(&app, path, Some(&command)), (true, true));
        let (bytes, _) = soundcraft_engine::io::session_bundle(app.engine.session()).unwrap();
        let mut reopened = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
        soundcraft_engine::io::open_session_bytes(&mut reopened.engine, "Monitoring.scraftz", &bytes).unwrap();
        assert_eq!(item_state(&reopened, path, Some(&command)), (true, true));
        invoke_menu(&mut reopened, &command, path);
        assert_eq!(item_state(&reopened, path, Some(&command)), (true, false));
        assert!(reopened.engine.undo_history().is_empty());
    }

    #[test]
    fn analog_saturation_menus_activate_processing_and_reveal_its_controls() {
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
        let view = "View > Mix Window Views > HEAT";
        let activate = "Options > Activate HEAT";
        let aliases = ui_aliases();
        for (path, command, label) in
            [(view, "view.mix_section", "Analog Saturation"), (activate, "options.analog_saturation", "Activate Analog Saturation")]
        {
            assert_eq!(command_for_path(path, &aliases).as_deref(), Some(command));
            assert_eq!(display_menu_label(path, path.rsplit(" > ").next().unwrap()), label);
            assert_eq!(item_state(&app, path, Some(command)), (true, false));
            invoke_menu(&mut app, command, path);
            assert_eq!(item_state(&app, path, Some(command)), (true, true));
        }
        assert!(app.ui.mix_views.iter().any(|view| view == "analog_saturation"));
        assert!(soundcraft_model::console::ConsoleColoration::of(&app.engine.session().edit).enabled);
    }

    #[test]
    fn display_guard_rejects_retired_labels_without_rejecting_own_processors() {
        for label in ["Beat Detective", "Activate HEAT", "BF-76", "Dyn3 De-Esser", "Lo-Fi"] {
            assert!(retired_feature_label(label).is_some(), "{label}");
        }
        // Deferred to RFC-0029: these keep the incumbent's label, so the guard must allow them.
        for label in [
            "Offline Processing",
            "AudioSuite",
            "Beat Analysis",
            "Elastic Audio",
            "Elastic Properties",
            "TrackPunch",
            "Pitch Shift Legacy",
            "Time Compression Expansion",
            "Rendered (High Quality)",
            "Maximizer",
            "Bit Crusher",
            "Room Reverb",
        ] {
            assert_eq!(retired_feature_label(label), None, "{label}");
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod commit_plugin_returns_tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable};
    use soundcraft_model::{ChannelFormat, Clip, FileFormat, Route, Session, TrackKind};

    #[test]
    fn commit_routing_prints_two_aligned_clap_return_stems_only_when_included() {
        let _palette = crate::theme::lock_test_palette();
        crate::clap_test_fixture::fixture_dir();
        let mut s = Session::default();
        s.edit.delay_compensation = true;
        let source_track = s.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Source"));
        let a = s.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Return A"));
        let b = s.add_track(TrackKind::Aux, ChannelFormat::Stereo, Some("Return B"));
        let a_bus = s.add_bus("First return", ChannelFormat::Stereo);
        let b_bus = s.add_bus("Second return", ChannelFormat::Stereo);
        s.track_mut(a).unwrap().mixer.input = Route::Bus(a_bus);
        s.track_mut(b).unwrap().mixer.input = Route::Bus(b_bus);
        let mut generated = vec![0.0; 4096];
        generated[1300] = 0.5;
        let rate = s.sample_rate.hz();
        let source = soundcraft_engine::io::add_source(
            &mut s,
            "Original generated impulse",
            craft_audio::AudioBuffer { sample_rate: rate, channels: vec![generated.clone(), generated] },
            None,
            FileFormat::Wav,
        );
        let clip = Clip::audio(s.new_clip_id(), "Impulse", source, 0, 0, 4096);
        soundcraft_engine::edit::place_clip(&mut s, source_track, clip);
        let mut engine = soundcraft_engine::Engine::new(s);
        engine.execute("mix.insert", &json!({"track": source_track, "slot": 0, "plugin": "clap:org.soundcraft.test.aux-stems"})).unwrap();
        for (port, bus) in [(51, a_bus), (52, b_bus)] {
            engine.execute("mix.plugin_aux_output", &json!({"track": source_track, "slot": 0, "port": port, "bus": bus})).unwrap();
        }
        engine.execute("mix.insert", &json!({"track": a, "slot": 0, "plugin": "clap:org.soundcraft.test.offline-effect"})).unwrap();
        let original = engine.session().clone();
        let mut excluded = soundcraft_engine::Engine::new(original.clone());
        let regular = excluded.execute("track.commit", &json!({"track": source_track, "include_plugin_returns": false})).unwrap();
        assert_eq!(regular["tracks"].as_array().unwrap().len(), 1);
        assert_eq!(excluded.session().tracks.len(), 4);
        assert!(!excluded.session().track(a).unwrap().inactive);
        assert!(!excluded.session().track(b).unwrap().inactive);

        let app = SoundApp::new(engine, None, crate::Services::default());
        let mut h = Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(egui::vec2(850.0, 640.0))
            .build_ui_state(move |ui, app| commit_routing_menu(app, ui, Some(&[source_track.0])), app);
        h.run_steps(3);
        h.get_by_label("Commit Routing").click();
        h.run_steps(2);
        h.get_by_label("Include Plugin Auxiliary Returns").click();
        h.run_steps(2);
        h.get_by_label("Commit").click();
        h.run_steps(3);
        let s = h.state().engine.session();
        assert_eq!(s.tracks.len(), 6, "{}", h.state().ui.status);
        for (name, expected) in [("Source.cm", 0.5f32), ("Return A.cm", 0.25), ("Return B.cm", -0.375)] {
            let track = s.tracks.iter().find(|track| track.name == name).unwrap();
            let clip = &track.clips()[0];
            assert_eq!(clip.start, 0);
            let audio = s.pool.get(clip.source().unwrap()).unwrap();
            for ch in &audio.buffer.channels {
                let (index, sample) = ch.iter().enumerate().max_by(|a, b| a.1.abs().total_cmp(&b.1.abs())).unwrap();
                assert_eq!(index, 1300, "{name}");
                assert!((*sample - expected).abs() < 1e-6, "{name} {sample}");
            }
        }
        h.state_mut().run("edit.undo", json!({})).unwrap();
        assert_eq!(h.state().engine.session().tracks, original.tracks);
    }
}
