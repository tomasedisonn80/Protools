//! SoundCraft's egui user interface.
//!
//! The UI is a thin shell over [`soundcraft_engine::Engine`]: it draws engine state and acts by
//! executing commands. It can be replaced without touching anything below it.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

/// SoundCraft as craft-update knows it, with its 128 px icon and accent colour: the update
/// prompt shows both, and an AppImage's menu entry gets the icon.
#[cfg(not(target_arch = "wasm32"))]
pub const UPDATE_APP: craft_update::app::App = craft_update::app::App {
    icon_png: Some(include_bytes!("../../../assets/app-icon/hicolor/128x128/apps/ai.storyteller.soundcraft.png")),
    accent: Some([0x1f, 0xa5, 0xc9]),
    ..craft_update::suite::SOUNDCRAFT
};

pub mod aaf_import;
#[cfg(not(target_arch = "wasm32"))]
pub mod agents;
pub mod appearance;
#[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
mod ara_editor;
pub mod bounce;
pub mod channel_titles;
#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "../../clap-host/tests/common/mod.rs"]
pub(crate) mod clap_test_fixture;
pub mod control;
pub mod credits;
pub mod dialogs;
pub mod docking;
pub mod edit_window;
pub mod fonts;
pub mod framework;
pub mod icons;
pub mod import;
pub mod localization;
pub mod menus;
mod midi_clipboard;
pub mod mix_window;
pub mod os_window;
pub mod palette;
mod stem_window;

pub mod panels;
pub use panels::windows::WorkspaceColumnViews;
#[cfg(not(target_arch = "wasm32"))]
mod network_surface;
pub mod preferences;
mod regular_windows;
#[cfg(not(target_arch = "wasm32"))]
mod renderer_link;
#[cfg(target_os = "linux")]
mod sample_clock;
pub mod shortcuts;
#[cfg(not(target_arch = "wasm32"))]
mod tempo_sync;
pub mod theme;
pub mod toolbar;
#[cfg(not(target_arch = "wasm32"))]
mod transport_link;
pub mod updates_ui;
#[cfg(not(target_arch = "wasm32"))]
mod video_output;
pub mod video_track;
pub mod waveform;
pub mod widgets;

use serde_json::{Value, json};
use soundcraft_engine::{Engine, TransportRequest};
use soundcraft_model::TrackId;
use soundcraft_playback::record::Trouble;
use soundcraft_playback::{OutputTrouble, Player};
use soundcraft_time::{Range, Samples};
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::sync::mpsc::Receiver;

pub use control::ControlRequest;
pub use dialogs::ops_windows;
use dialogs::recent;
pub use dialogs::recovery;
pub use dialogs::spot;
pub use panels::extra_windows;
pub use panels::midi_editor;
pub use panels::sampler_window;
pub use panels::score_editor;
pub use panels::video_window;
pub use panels::windows;

mod app;
mod capture;
mod catalog_audio;
mod media_tasks;
mod midi_keyboard;
mod services;
mod state;

#[cfg(test)]
mod exit_hook_tests;

#[cfg(test)]
use app::{automation_step_due, editor_changes, editor_states_due, failed_plugin_status};
pub use channel_titles::{os_title, os_title_with_section};
pub use services::{SaveLogsFn, Services};
pub(crate) use state::DragCapture;
pub use state::{DragSource, MainWindow};

/// The version line this build reports: the app binary sets the compiled identity once at start-up
/// (a Nightly build's exact feed version), so About and diagnostics never guess it.
static BUILD_VERSION: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Record the compiled version. Later calls are ignored: the first value is the process's build.
pub fn set_build_version(version: String) {
    let _ = BUILD_VERSION.set(version);
}

/// The compiled version, or the crate's own when no binary recorded one (tests, the web build).
pub fn build_version() -> &'static str {
    BUILD_VERSION.get().map_or(env!("CARGO_PKG_VERSION"), String::as_str)
}

/// A user parameter preset kept as the starting settings for new inserts of one plugin.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct InsertDefaultPreset {
    pub name: String,
    pub params: std::collections::BTreeMap<String, f32>,
}

/// File favorites and per-library filter preferences on this machine.
#[derive(Clone, Debug, Default, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct WorkspaceAssetFavorites {
    assets: std::collections::BTreeSet<std::path::PathBuf>,
    libraries: std::collections::BTreeSet<std::path::PathBuf>,
    #[serde(skip)]
    revision: u64,
}

/// Personal ratings for files in Workspace libraries.
#[derive(Clone, Debug, Default, serde::Deserialize, serde::Serialize)]
#[serde(transparent)]
pub struct WorkspaceAssetRatings(std::collections::BTreeMap<std::path::PathBuf, u8>);

/// UI state (serde, so agents can read and set it).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct UiState {
    /// File › Open Recent, newest first (see `recent`).
    pub recent_sessions: Vec<String>,
    /// Show the session launcher when the desktop starts without a document.
    pub launcher_at_startup: bool,
    /// Show the session launcher after a successful Close Session.
    pub launcher_after_close: bool,
    /// Stable catalog IDs favorited in the insert and instrument choosers.
    pub favorite_plugins: std::collections::BTreeSet<String>,
    /// Default user presets by catalog ID, applied to newly created inserts.
    pub insert_default_presets: std::collections::BTreeMap<String, InsertDefaultPreset>,
    /// Catalog IDs offered as quick choices in an audio insert menu.
    pub default_eq: Option<String>,
    pub default_dynamics: Option<String>,
    /// Grouping for the plugin browser in an audio insert menu.
    pub plugin_menu_organization: preferences::PluginMenuOrganization,
    /// Monitor trim and stereo downmix to use when creating a session.
    pub renderer_monitor_default: soundcraft_model::renderer_monitor::Profile,
    /// Personal calibration of this workstation's binaural monitor, never saved in a project.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub headphone_profile: Option<soundcraft_model::renderer_monitor::HeadphoneProfile>,
    /// Named, portable monitor profiles available to every project on this desktop.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub renderer_monitor_presets: std::collections::BTreeMap<String, soundcraft_model::renderer_monitor::Profile>,
    /// Saved mix link patterns shared by the new and existing group dialogs.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub group_link_presets: std::collections::BTreeMap<String, dialogs::GroupLinkPreset>,
    /// Project parent folders used by New Session, most recently used first.
    pub session_locations: Vec<String>,
    /// Desktop template catalog. File contents stay in the user's chosen location.
    pub session_templates: std::collections::BTreeMap<String, Vec<String>>,
    /// Named attribute choices used by Session Data import.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub session_import_profiles: std::collections::BTreeMap<String, Vec<dialogs::SessionImportAttribute>>,
    pub docking: docking::Workspace,
    #[serde(default = "docking::mix_default")]
    pub mix_docking: docking::Workspace,
    /// [`docking::LAYOUT_VERSION`] of `docking` and `mix_docking`; 0 in settings saved before it.
    #[serde(default)]
    pub docking_version: u32,
    pub window: MainWindow,
    pub show_tracks_list: bool,
    pub show_clip_list: bool,
    pub show_transport: bool,
    pub show_memory_locations: bool,
    pub show_big_counter: bool,
    pub show_undo_history: bool,
    /// Display creation times beside Undo History entries.
    pub undo_history_show_timestamps: bool,
    pub show_session_info: bool,
    pub show_audio_health: bool,
    pub show_loudness: bool,
    pub show_about: bool,
    pub show_midi_editor: bool,
    pub show_universe: bool,
    pub narrow_mix: bool,
    /// Mix window sections: inserts_ae, inserts_fj, sends_ae, sends_fj, io, comments, eq_curve, delay_compensation, color.
    pub mix_views: Vec<String>,
    /// Edit window track-header columns: io, inserts_ae, sends_ae, comments, color.
    pub edit_views: Vec<String>,
    /// How strongly Edit and Mix backgrounds take on track colors, 0..1.
    pub track_tint: f32,
    /// Brightness and saturation of the background tint. A setting of 0.5 uses the assigned color.
    pub track_tint_brightness: f32,
    pub track_tint_saturation: f32,
    /// Open plugin windows (track, slot).
    pub plugin_windows: Vec<(TrackId, usize)>,
    /// Sends with floating controls (track, slot), in opening order.
    #[serde(skip)]
    pub send_windows: Vec<(TrackId, usize)>,
    /// Tracks with floating Output controls, in opening order.
    #[serde(skip)]
    pub output_windows: Vec<TrackId>,
    pub audiosuite: Option<String>,
    pub status: String,
    pub show_automation: bool,
    pub show_color_palette: bool,
    pub show_disk_usage: bool,
    pub show_system_usage: bool,
    pub show_task_manager: bool,
    pub defer_media_during_playback: bool,
    pub show_metadata: bool,
    pub show_event_list: bool,
    pub show_midi_keyboard: bool,
    pub show_workspace: bool,
    pub show_configurations: bool,
    pub show_playback_engine: bool,
    /// Setup › Preferences. The selected page is kept per machine; the search and staged values
    /// live in [`preferences::PreferencesState`] and are discarded when the window closes.
    pub show_preferences: bool,
    pub preferences_page: preferences::PreferencesPage,
    pub preferences_window_pos: Option<[f32; 2]>,
    pub reduce_visual_effects: preferences::ReduceVisualEffects,
    pub tooltips: widgets::TooltipSettings,
    pub undo_levels: usize,
    pub auto_name_separated_clips: bool,
    pub preserve_fades_when_editing: bool,
    /// Keep live preamp gains on the same device and channel when opening a session.
    pub preserve_preamp_gains_on_open: bool,
    /// Use the displayed position for unnamed Memory Locations created during playback.
    pub auto_name_memory_locations: bool,
    /// Choose a palette swatch for new timed markers that do not specify a color.
    pub auto_marker_color: bool,
    /// Per-machine increment for the Clip Gain Nudge shortcuts, in dB.
    pub clip_gain_nudge_db: f64,
    pub audio_clip_double_click: preferences::AudioClipDoubleClick,
    pub fade_presets: std::collections::BTreeMap<String, dialogs::FadePreset>,
    pub sliced_loop_fade_ms: f64,
    pub sliced_loop_fade_shape: soundcraft_model::FadeShape,
    pub midi_clip_double_click_separate: bool,
    pub midi_controller_pencil_ms: u16,
    pub new_tracks_tick_timebase: bool,
    pub new_audio_tracks_elastic: String,
    pub new_playlists_at_top: bool,
    pub show_target_playlists_after_send: bool,
    /// Create a routed Click track when starting a session (Preferences › MIDI).
    pub auto_click_track: bool,
    /// Collapse the Edit range to its start when a MIDI or Score editor opens.
    pub clear_range_on_musical_editor_open: bool,
    /// Keep the session position in Edit track numbers when earlier tracks are hidden.
    pub keep_hidden_track_numbers: bool,
    /// Clip List clicks also select the matching clip in the timeline.
    pub edit_selection_follows_clip_list: bool,
    pub convert_imported_wav_to_bwf: bool,
    /// The level a send made in the Mix window starts at (Preferences › Mixing).
    pub sends_default: preferences::SendsDefault,
    /// Show the metered signal on each assigned send slot.
    pub show_send_assignment_meter: bool,
    /// Set linked panners to the adjusted value instead of moving them by the same amount.
    pub absolute_group_pan: bool,
    /// Display and entry units for delay compensation.
    pub delay_time_mode: preferences::DelayTimeMode,
    pub zoom_toggle: preferences::ZoomToggleSettings,
    pub edit_length_seconds: u32,
    /// Match the pinned track region to its contents instead of keeping the chosen height.
    pub pinned_area_auto_fit: bool,
    pub pinned_area_fixed_height: f32,
    pub release_input_on_disarm: bool,
    pub after_write: preferences::AfterWrite,
    pub trim_coalesce: preferences::TrimCoalesce,
    pub include_sends_in_trim: bool,
    pub pencil_pattern: Option<soundcraft_engine::cmd::AutomationPattern>,
    pub automation_match_ms: u32,
    pub allow_latch_prime_in_stop: bool,
    pub enable_automation_in_record: bool,
    /// Show Direct or Playback on the Mix input-monitoring switch.
    pub console_monitor_indicators: bool,
    /// Stopped tracks use explicit input monitoring even when armed.
    pub mute_armed_while_stopped: bool,
    pub noise_burst_protection: bool,
    pub thin_automation_after_pass: bool,
    pub auto_arm_plugin_automation: bool,
    pub automation_thin_tolerance: f32,
    /// Scheduled session history (Preferences › Operation), kept per installation.
    pub historical_checkpoints: preferences::CheckpointPreferences,
    /// Score pencil note duration and velocity, kept per installation.
    pub score_entry: score_editor::ScoreEntryDefaults,
    /// The audio device choice (Setup › Playback Engine), kept with the preferences: per machine.
    pub audio: soundcraft_playback::AudioConfig,
    /// The Mix window lives in its own native window (Window › Mix in Separate Window); the main
    /// window then always shows Edit.
    pub mix_separate: bool,
    pub show_io_setup: bool,
    pub show_shortcuts: bool,
    pub show_clip_effects: bool,
    pub show_beat_detective: bool,
    pub show_tempo_ops: bool,
    pub show_time_ops: bool,
    pub show_midi_ops: bool,
    pub show_rtp: bool,
    pub show_score: bool,
    /// Window › Sketch: standalone scene-based clip-cell sketch.
    #[serde(default)]
    pub show_sketch: bool,
    /// Path shown by the Sketch window's Open and Save buttons.
    #[serde(default)]
    pub sketch_path: String,
    /// Audio file the Sketch window imports into a cell.
    #[serde(default)]
    pub sketch_media_path: String,
    /// Keep the floating Score Editor above other editing panels.
    pub score_always_on_top: bool,
    /// Update the Score passage and scroll position as the Edit selection changes.
    pub score_follow_edit: bool,
    /// How the Score Editor scrolls during and immediately after playback.
    pub score_playback_scroll: score_editor::ScorePlaybackScroll,
    /// Empty bars appended after the last written measure.
    pub score_additional_bars: u32,
    /// Page being viewed in the Score Editor (0-based).
    pub score_page: usize,
    /// Draw swung eighth pairs as straight eighths without changing MIDI timing.
    pub score_straight_swing: bool,
    pub score_page_fit: crate::panels::score_editor::ScorePageFit,
    pub show_search: bool,
    /// Window › Video, Window › Video Universe, timecode burn-in in the Video window.
    pub show_video: bool,
    pub show_video_universe: bool,
    pub video_burn_in: bool,
    /// Prefer GPU color conversion in the native video preview when available.
    pub video_accelerate: bool,
    /// Placement and appearance of the Video window's timecode overlay.
    pub video_timecode_style: panels::video_window::VideoTimecodeStyle,
    /// Keep the floating Video window above other editing panels.
    pub video_always_on_top: bool,
    /// Scale the picture to the full Video viewport instead of preserving its aspect ratio.
    pub video_stretch_picture: bool,
    pub workspace_dir: String,
    /// Saved paths for the Workspace’s Favorite Folders menu on this machine.
    pub workspace_favorite_folders: Vec<String>,
    pub workspace_asset_favorites: WorkspaceAssetFavorites,
    #[serde(skip_serializing_if = "WorkspaceAssetRatings::is_empty")]
    pub workspace_asset_ratings: WorkspaceAssetRatings,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub workspace_library_roots: BTreeSet<std::path::PathBuf>,
    /// Default desktop storage for synchronized shared-project snapshots.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shared_project_cache_root: Option<String>,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub workspace_transfer_only_roots: BTreeSet<std::path::PathBuf>,
    #[serde(skip_serializing_if = "WorkspaceColumnViews::is_empty")]
    pub workspace_column_views: WorkspaceColumnViews,
    pub configurations: Vec<(String, Value)>,
    /// Interface language (`ui.language`).
    pub language: localization::Language,
    pub english_automatic_names: bool,
    /// Appearance (`ui.theme`): dark by default, light or follow the system on request.
    pub theme: theme::ThemeMode,
    /// The main window's size (logical points) and maximized state, and the interface scale, as
    /// the desktop app last saw them; it restores them at launch.
    pub window_size: [f32; 2],
    pub window_maximized: bool,
    pub ui_scale: f32,
    /// MIDI input ports switched off in Setup, by name (all others are used).
    pub midi_inputs_off: Vec<String>,
}

impl Default for UiState {
    fn default() -> Self {
        UiState {
            recent_sessions: Vec::new(),
            launcher_at_startup: false,
            launcher_after_close: false,
            favorite_plugins: Default::default(),
            insert_default_presets: Default::default(),
            default_eq: None,
            default_dynamics: None,
            plugin_menu_organization: preferences::PluginMenuOrganization::default(),
            renderer_monitor_default: Default::default(),
            headphone_profile: None,
            renderer_monitor_presets: Default::default(),
            group_link_presets: Default::default(),
            session_locations: Vec::new(),
            session_templates: Default::default(),
            session_import_profiles: Default::default(),
            docking: docking::edit_default(),
            mix_docking: docking::mix_default(),
            docking_version: docking::LAYOUT_VERSION,
            window: MainWindow::Edit,
            show_tracks_list: true,
            show_clip_list: true,
            show_transport: false,
            show_memory_locations: false,
            show_big_counter: false,
            show_undo_history: false,
            undo_history_show_timestamps: false,
            show_session_info: false,
            show_audio_health: false,
            show_loudness: false,
            show_about: false,
            show_midi_editor: false,
            show_universe: false,
            narrow_mix: false,
            mix_views: vec!["inserts_ae".into(), "sends_ae".into(), "io".into(), "color".into()],
            edit_views: vec!["color".into()],
            track_tint: 0.5,
            track_tint_brightness: 0.5,
            track_tint_saturation: 0.5,
            plugin_windows: Vec::new(),
            send_windows: Vec::new(),
            output_windows: Vec::new(),
            audiosuite: None,
            status: String::new(),
            show_automation: false,
            show_color_palette: false,
            show_disk_usage: false,
            show_system_usage: false,
            show_task_manager: false,
            defer_media_during_playback: false,
            show_metadata: false,
            show_event_list: false,
            show_midi_keyboard: false,
            show_workspace: false,
            show_configurations: false,
            show_playback_engine: false,
            show_preferences: false,
            preferences_page: preferences::PreferencesPage::default(),
            preferences_window_pos: None,
            reduce_visual_effects: preferences::ReduceVisualEffects::default(),
            tooltips: widgets::TooltipSettings::default(),
            undo_levels: 64,
            auto_name_separated_clips: false,
            preserve_fades_when_editing: false,
            preserve_preamp_gains_on_open: false,
            auto_name_memory_locations: false,
            auto_marker_color: false,
            clip_gain_nudge_db: 1.0,
            audio_clip_double_click: preferences::AudioClipDoubleClick::default(),
            fade_presets: std::collections::BTreeMap::new(),
            sliced_loop_fade_ms: 0.,
            sliced_loop_fade_shape: soundcraft_model::FadeShape::default(),
            midi_clip_double_click_separate: false,
            midi_controller_pencil_ms: 30,
            new_tracks_tick_timebase: false,
            new_audio_tracks_elastic: "none".into(),
            new_playlists_at_top: false,
            show_target_playlists_after_send: false,
            auto_click_track: false,
            clear_range_on_musical_editor_open: false,
            keep_hidden_track_numbers: true,
            edit_selection_follows_clip_list: true,
            convert_imported_wav_to_bwf: false,
            sends_default: preferences::SendsDefault::default(),
            show_send_assignment_meter: false,
            absolute_group_pan: false,
            delay_time_mode: Default::default(),
            zoom_toggle: preferences::ZoomToggleSettings::default(),
            edit_length_seconds: 30,
            pinned_area_auto_fit: true,
            pinned_area_fixed_height: 120.0,
            release_input_on_disarm: false,
            after_write: preferences::AfterWrite::default(),
            trim_coalesce: preferences::TrimCoalesce::default(),
            include_sends_in_trim: false,
            pencil_pattern: None,
            automation_match_ms: 250,
            allow_latch_prime_in_stop: false,
            enable_automation_in_record: true,
            console_monitor_indicators: false,
            mute_armed_while_stopped: false,
            noise_burst_protection: false,
            thin_automation_after_pass: false,
            auto_arm_plugin_automation: false,
            automation_thin_tolerance: 0.1,
            historical_checkpoints: preferences::CheckpointPreferences::default(),
            score_entry: score_editor::ScoreEntryDefaults::default(),
            audio: soundcraft_playback::AudioConfig::default(),
            mix_separate: false,
            show_io_setup: false,
            show_shortcuts: false,
            show_clip_effects: false,
            show_beat_detective: false,
            show_tempo_ops: false,
            show_time_ops: false,
            show_midi_ops: false,
            show_rtp: false,
            show_score: false,
            show_sketch: false,
            sketch_path: String::new(),
            sketch_media_path: String::new(),
            score_always_on_top: false,
            score_follow_edit: true,
            score_playback_scroll: score_editor::ScorePlaybackScroll::default(),
            score_additional_bars: 0,
            score_page: 0,
            score_straight_swing: false,
            score_page_fit: Default::default(),
            show_search: false,
            show_video: false,
            show_video_universe: false,
            video_burn_in: false,
            video_accelerate: false,
            video_timecode_style: Default::default(),
            video_always_on_top: false,
            video_stretch_picture: false,
            workspace_dir: String::new(),
            workspace_favorite_folders: Vec::new(),
            workspace_asset_favorites: WorkspaceAssetFavorites::default(),
            workspace_asset_ratings: WorkspaceAssetRatings::default(),
            workspace_library_roots: BTreeSet::new(),
            shared_project_cache_root: None,
            workspace_transfer_only_roots: BTreeSet::new(),
            workspace_column_views: WorkspaceColumnViews::default(),
            configurations: Vec::new(),
            language: localization::Language::default(),
            english_automatic_names: true,
            theme: theme::ThemeMode::Dark,
            window_size: [1600.0, 1000.0],
            window_maximized: false,
            ui_scale: 1.0,
            midi_inputs_off: Vec::new(),
        }
    }
}

/// File-system-safe folder name for a plugin id (`clap:com.x.y` → `clap_com.x.y`).
pub fn preset_folder_name(plugin: &str) -> String {
    plugin.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' { c } else { '_' }).collect()
}

/// On the first frame, maximizes a window too big for the screen it opened on (sized on a larger
/// monitor) instead of letting it run off the edge; its saved size is kept for that monitor.
pub fn fit_window_to_screen(ctx: &egui::Context) {
    let (inner, monitor) = ctx.input(|i| (i.viewport().inner_rect, i.viewport().monitor_size));
    if ctx.cumulative_pass_nr() == 0 && inner.zip(monitor).is_some_and(|(r, m)| (r.size() - m).max_elem() > 0.0) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(true));
    }
}

/// Ballistic meter display state per strip, one level and peak hold per channel. Channels 0 and 1
/// are the stereo pair (a mono strip repeats channel 0 in 1); a surround or immersive strip fills
/// as many as it has, up to [`soundcraft_mix::MAX_CHANNELS`].
#[derive(Debug, Clone, Copy, Default)]
pub struct MeterDisplay {
    pub level: [f32; soundcraft_mix::MAX_CHANNELS],
    pub hold: [f32; soundcraft_mix::MAX_CHANNELS],
    /// Seconds since each channel's peak hold was last set.
    pub hold_age: [f32; soundcraft_mix::MAX_CHANNELS],
    /// Integrated power per channel, for an integrating meter profile.
    pub integration: [f32; soundcraft_mix::MAX_CHANNELS],
    pub clip: bool,
    /// Seconds since the last clipped sample, for a timed clip indication.
    pub clip_age: f32,
    pub gr: f32,
    /// [`soundcraft_mix::PluginFailures::count`] as last seen.
    pub plugin_failures: u32,
}

impl MeterDisplay {
    /// Whether any channel still shows a level or a peak hold, so the meter keeps falling (or its
    /// hold has yet to expire) and needs repainting.
    pub fn is_moving(&self) -> bool {
        self.level.iter().chain(&self.hold).any(|v| *v > 0.0001)
    }
}

/// An in-progress mouse gesture in the Edit window.
#[derive(Debug, Clone)]
pub enum Gesture {
    Select {
        track: TrackId,
        anchor: Samples,
        tracks: Vec<TrackId>,
    },
    MoveClips {
        clips: Vec<soundcraft_model::ClipId>,
        grab_at: Samples,
        delta: Samples,
        from_track: TrackId,
        to_track: TrackId,
        midi_drop: Option<(TrackId, Range)>,
    },
    SeparateMove {
        clip: soundcraft_model::ClipId,
        range: Range,
        from_track: TrackId,
        to_track: TrackId,
        to: Samples,
    },
    RenderMidiClip {
        clip: soundcraft_model::ClipId,
        offset: Samples,
        landing: Option<(TrackId, Samples)>,
    },
    TrimStart {
        clip: soundcraft_model::ClipId,
        track: TrackId,
        to: Samples,
        audition: bool,
    },
    TrimEnd {
        clip: soundcraft_model::ClipId,
        track: TrackId,
        to: Samples,
        audition: bool,
    },
    StretchEdge {
        clip: soundcraft_model::ClipId,
        start: bool,
        to: Samples,
    },
    Fade {
        clip: soundcraft_model::ClipId,
        track: TrackId,
        fade_in: bool,
        to: Samples,
    },
    FadeCurve {
        clip: soundcraft_model::ClipId,
        fade_in: bool,
        curvature: f32,
        anchor: (f32, f32),
        height: f32,
    },
    Scrub {
        track: TrackId,
        last: Samples,
        anchor: Option<Samples>,
    },
    TimelineRange {
        anchor: Samples,
        original: Option<Range>,
        preview: Range,
    },
    RulerPan {
        origin_x: f32,
        initial_scroll: Samples,
    },
    Fader {
        track: TrackId,
        start_db: f32,
    },
    SendFader {
        track: TrackId,
        slot: usize,
    },
    SendPan {
        track: TrackId,
        slot: usize,
    },
    ClipGain {
        clip: soundcraft_model::ClipId,
        track: TrackId,
        pos: f32,
        anchor: (f32, f32),
        fine: bool,
        fader_bottom: egui::Pos2,
    },
    Pencil {
        track: TrackId,
        points: Vec<(Samples, f32)>,
    },
    PencilPattern(PencilPattern),
    Breakpoint {
        track: TrackId,
        param: soundcraft_model::AutoParam,
        at: Samples,
    },
    MidiClip {
        track: TrackId,
        from: Samples,
        to: Samples,
    },
    ZoomBox {
        start: f32,
    },
}

/// A patterned pencil gesture stores its preview without changing the session.
#[derive(Debug, Clone)]
pub struct PencilPattern {
    track: TrackId,
    param: soundcraft_model::AutoParam,
    shape: soundcraft_engine::cmd::AutomationPattern,
    start: Samples,
    first_value: f32,
    end: Samples,
    other_value: f32,
    points: Vec<soundcraft_model::AutomationPoint>,
}

/// The curve underneath a touched fader, captured before recording overwrites it.
struct TouchVolume {
    track: TrackId,
    previous: Option<soundcraft_model::AutomationLane>,
    last_at: Samples,
}

struct VcaRide {
    db: f32,
    previous_fader: f32,
}

struct TrimFader {
    track: TrackId,
    slot: Option<usize>,
    previous: Option<soundcraft_model::AutomationLane>,
    last_at: Samples,
    db: f32,
}

/// The curve and static fallback that were present before a control began its latch.
struct LatchedAutomation {
    previous: Option<soundcraft_model::AutomationLane>,
    default: f32,
    first_at: Option<Samples>,
    last_at: Option<Samples>,
}

struct SavedLatchPass {
    punch_at: Samples,
    controls: std::collections::BTreeSet<(u64, soundcraft_model::AutoParam)>,
}

struct PluginParamDrag {
    track: TrackId,
    slot: usize,
    param: &'static str,
    at: Samples,
}

struct MuteHold {
    start: Samples,
    muted: bool,
    pointer: bool,
}

#[derive(Default)]
struct VolumePreview {
    proposals: std::collections::BTreeMap<TrackId, f32>,
    audition_stored: bool,
}

pub struct SoundApp {
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) renderer_link: renderer_link::Client,
    #[cfg(not(target_arch = "wasm32"))]
    transport_link: transport_link::Link,
    pub engine: Engine,
    /// The session path as of the last frame, and whether the recent list changed since the host
    /// last saved it (see `recent`).
    recent_seen: Option<String>,
    recent_changed: bool,
    /// When the recent sessions were last checked for existence, which list, and the result.
    recent_checked: Option<(f64, Vec<String>, Vec<bool>)>,
    pub player: Option<Player>,
    /// Input capture, opened on first record.
    pub recorder: Option<soundcraft_playback::record::Recorder>,
    /// A take pass containing mixer buses records from the output callback instead.
    routed_recorder: Option<soundcraft_playback::record::Recorder>,
    track_punches: std::collections::BTreeMap<TrackId, app::TrackPunch>,
    record_start: Samples,
    waiting_for_midi_note: bool,
    pending_online_record: Option<crate::state::PendingOnlineRecord>,
    deck_rehearsal: bool,
    selection_preview: bool,
    /// Punch range to trim the take to (pre/post-roll recordings).
    punch: Option<Range>,
    /// Timed renderer positions awaiting the placement of their bounded audio take.
    renderer_punch: Vec<soundcraft_model::renderer_inputs::PositionUpdate>,
    recorder_failed: bool,
    /// MIDI device input, opened on the first frame of an app that has an audio engine.
    pub midi_inputs: Option<soundcraft_playback::midi::MidiInputs>,
    notation_companion: Option<std::path::PathBuf>,
    pub(crate) instrument_midi_learning: Option<(TrackId, &'static str, &'static str)>,
    midi_activity: app::MidiActivity,
    surface_feedback: app::SurfaceFeedback,
    computer_keyboard: midi_keyboard::ComputerKeyboard,
    /// When the MIDI ports were last looked for (app uptime, seconds).
    midi_scan_at: f64,
    ltc_source: Option<(u16, soundcraft_time::FrameRate)>,
    ltc_chase_clock: Option<f64>,
    picture_ltc: Option<(Samples, Option<f64>)>,
    midi_chase_started: bool,
    pub(crate) midi_step: app::LiveStepInput,
    midi_chase_lock_frames: Option<u16>,
    midi_chase_clock: Option<(f64, soundcraft_time::FrameRate)>,
    pending_picture_start: Option<crate::state::PendingPictureStart>,
    midi_freewheeling: bool,
    /// MIDI played during the current record pass.
    midi_take: Vec<soundcraft_playback::midi::RecordedMidi>,
    /// Recorded MIDI events of the current pass that were dropped before they got here.
    midi_take_lost: u64,
    /// The MIDI input each record-enabled track had when the current pass started: the pass
    /// records from it even if the track is switched to another device meanwhile.
    midi_take_inputs: Vec<(TrackId, soundcraft_model::Route)>,
    /// The session snapshot prepared for the next Play, if playback was primed.
    primed_playback: Option<std::sync::Arc<soundcraft_model::Session>>,
    /// Where an audible fast-forward or rewind should stop.
    shuttle_target: Option<Samples>,
    /// QuickPunch regions recorded from the current continuous take, and the open punch start.
    quick_punch_spans: Vec<Range>,
    quick_punch_start: Option<Samples>,
    /// The loop the transport is playing round, when it was started with one.
    play_loop: Option<Range>,
    last_pulled_picture_position: Option<Samples>,
    /// Input this take lost to a slow disk, as last reported (ms).
    lost_shown: u64,
    /// Where the takes being recorded go, autosaved with the session so a crash can't lose them.
    take_plan: Option<soundcraft_engine::io::Recording>,
    pub ui: UiState,
    /// Temporary Mix view filter for bus users, independent of saved visibility.
    bus_users_filter: Option<soundcraft_model::BusId>,
    pub audio_health_report: Option<Result<Value, String>>,
    midi_clipboard: Option<midi_clipboard::Paste>,
    pub(crate) midi_event_filter: panels::windows::MidiEventFilter,
    pub(crate) midi_event_note: Option<panels::windows::EventListNoteDraft>,
    pub services: Services,
    /// Set only by a desktop host after installing an OS menu bar.
    pub native_menu_bar: bool,
    /// Folder for crash-recovery autosaves (native apps set it).
    pub autosave_dir: Option<std::path::PathBuf>,
    /// Where the takes of a session never saved go without an autosave folder: made once per run, under the temporary folder.
    fallback_take_dir: Option<std::path::PathBuf>,
    /// Writes the open session's autosaves in the background, once there is something to write.
    autosaver: Option<soundcraft_engine::autosave::Autosaver>,
    /// The document revision last handed to the autosaver (0 once that autosave is stale).
    autosaved_rev: u64,
    checkpoint_schedule: Option<app::CheckpointSchedule>,
    /// Unsaved work that earlier runs left in the autosave folder, offered for recovery.
    pub leftovers: Vec<soundcraft_engine::autosave::Leftover>,
    /// The document revision last autosaved after a caught panic.
    panic_rev: u64,
    /// Folder for user plugin presets (native apps set it).
    pub preset_dir: Option<std::path::PathBuf>,
    last_autosave: Option<std::time::Instant>,
    pub dialogs: dialogs::Dialogs,
    pub aaf_import: aaf_import::ImportState,
    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    ara_editor: Option<ara_editor::Active>,
    stem_window: stem_window::State,
    pub(crate) updates_rt: updates_ui::Runtime,
    pub meters: HashMap<TrackId, MeterDisplay>,
    pub main_meter: MeterDisplay,
    /// Reused meter snapshot, taken from the player at an adaptive rate by `logic`: the highest
    /// peaks since the previous take. The only reader of the player's meters; windows read this.
    pub(crate) meter_snapshot: soundcraft_playback::MeterSnapshot,
    pub gesture: Option<Gesture>,
    pub edit_layout: edit_window::EditLayout,
    pub midi: midi_editor::MidiEditorState,
    pub midi_second: midi_editor::MidiEditorState,
    pub show_midi_editor_second: bool,
    pub ops: ops_windows::OpsState,
    pub extra: extra_windows::ExtraState,
    pub palette: palette::PaletteState,
    pub(crate) color_palette: panels::windows::ColorPaletteState,
    pub(crate) workspace_windows: panels::windows::WorkspaceWindows,
    media_tasks: media_tasks::MediaTasks,
    waveform_worker: Option<std::sync::mpsc::Receiver<Option<soundcraft_engine::io::SessionWaveformResult>>>,
    pub(crate) transcript_window: panels::windows::TranscriptWindow,
    auto_transcript: panels::windows::transcript_auto::AutoTranscript,
    pub preferences: preferences::PreferencesState,
    clip_list_selection: Option<panels::ClipListSelection>,
    playlist_visibility: edit_window::PlaylistVisibility,
    /// Bring the separate Mix window to the front on the next frame.
    pub(crate) focus_mix: bool,
    /// Scroll Into View: the track each window brings to its top (Edit) or left (Mix) when it
    /// next draws, so a window not on screen catches up when it is shown.
    pub(crate) edit_scroll_into_view: Option<TrackId>,
    pub(crate) mix_scroll_into_view: Option<TrackId>,
    pub synthetic: Vec<egui::Event>,
    /// The one synthetic batch handed to egui and not yet applied by a settled UI pass. Hidden
    /// logic-only ticks neither apply nor drop it.
    synthetic_batch: Option<Vec<egui::Event>>,
    /// A scripted press was injected and its release has not been applied by a UI pass yet.
    synthetic_pointer_active: bool,
    /// Cancel that press before the next egui input pass, without a release click/drop.
    cancel_synthetic_pointer: bool,
    /// `ui.key` requests waiting for the framework's injected input to run.
    injected_acks: VecDeque<control::InjectedAck>,
    /// A key/text batch crossed its deadline after [`Self::raw_input_hook`] had already appended it
    /// to the pass. Do not dispatch that stale copy through shortcuts or widgets.
    cancel_synthetic_keys: bool,
    /// A scroll/zoom batch crossed its deadline after [`Self::raw_input_hook`] appended it to the
    /// pass. Removing the event is not enough: egui has already folded it into
    /// `InputState.smooth_scroll_delta`/`zoom_delta` and its frame-to-frame wheel smoothing.
    /// [`Self::ui`] rebuilds the pass input from [`Self::input_before_scroll`].
    cancel_synthetic_scroll: bool,
    /// The input state and the host's own raw input from before the hook appended a scroll/zoom
    /// batch. Replaying that raw from here drops the batch's wheel/zoom contribution without
    /// losing real input.
    input_before_scroll: Option<(egui::InputState, egui::RawInput)>,
    /// The exact events (the batch plus the hover `PointerMoved`s added for it) [`Self::raw_input_hook`]
    /// appended to the retained raw input. A host such as eframe hands the hook-mutated input back on
    /// the next tick, so that copy is removed before the batch is appended again: one pending batch
    /// must never grow into two copies per hidden tick.
    injected_events: Vec<egui::Event>,
    /// Where [`Self::injected_events`] starts in that retained input, when that is known. Shortcut
    /// handling and batch acknowledgement use this position to identify the injected events by
    /// provenance instead of by their (host-collidable) key values.
    injected_at: usize,
    /// The host's physical `keys_down` after the key events in this frame's raw input, before the
    /// synthetic batch was appended. `ui` restores this after egui processed the scripted release,
    /// so a scripted press while the user holds the same key does not report the key as up.
    host_keys_down: Option<std::collections::HashSet<egui::Key>>,
    /// The pointer/keyboard state of the last known UI phase. A hidden logic-only tick must not act
    /// on the previous pass's stale input.
    pointer_down: bool,
    wants_keyboard: bool,
    /// Where a dropped audio file loads into a track's sampler (last frame's rects).
    pub sample_drop_targets: Vec<(egui::Rect, TrackId)>,
    /// Hosted instrument drop areas retained until the edit view has handled a clip gesture.
    pub(crate) clip_sample_drop_targets: Vec<(egui::Rect, egui::LayerId, TrackId)>,
    /// Files dropped on the window, captured at the start of the UI pass before the font gate.
    pending_drops: Vec<(egui::DroppedFileHandle, Option<egui::Pos2>)>,
    /// Dropped files the side panels did not claim, for the native/browser shell to open or import.
    host_drops: Vec<egui::DroppedFileHandle>,
    sample_reads: Vec<sampler_window::SampleRead>,
    synthetic_grace: u32,
    control_rx: Option<Receiver<ControlRequest>>,
    /// Agents in the open window through the ArtCraft Launcher's switch ([`agents::Agents`]).
    #[cfg(not(target_arch = "wasm32"))]
    agents: Option<agents::Agents>,
    /// The folders of the agent whose queued input is still being applied: what that input runs is
    /// the agent's, and stays inside them ([`SoundApp::ui`]).
    agent_input_roots: Option<std::sync::Arc<soundcraft_engine::file_access::AutomationRoots>>,
    /// Gestures whose reply waits for their events to be applied by a UI pass, in request order.
    gesture_acks: VecDeque<control::GestureAck>,
    pending_shots: Vec<control::PendingShot>,
    /// Session identity for screenshot/request binding; changes when the open session is replaced.
    doc_epoch: u64,
    /// Fresh viewport geometry from the host's raw input, including hidden logic-only ticks.
    host_geometry: Option<control::CaptureGeometry>,
    /// Monotonic host clock for transport simulation and frame pacing (never the UI input time).
    last_tick: Option<web_time::Instant>,
    /// Test-only offset added to the monotonic clock.
    clock_offset: std::time::Duration,
    /// Test-only frozen clock. Once a test advances time, `clock_now` returns this instead of the
    /// wall clock, so frame pacing and transport assertions do not depend on how long the test
    /// host took to lay the frame out.
    test_clock: Option<web_time::Instant>,
    /// Monotonic seconds since the app started, accumulated from [`Self::last_tick`].
    uptime: f64,
    /// When the last settled UI pass (a rendered frame) ran. Frame statistics describe rendered
    /// frames, not layout passes or hidden logic ticks.
    last_rendered_tick: Option<web_time::Instant>,
    /// An insert just picked from its menu, opened once the audio engine has its instance.
    pub(crate) pending_open: Option<(TrackId, usize)>,
    pub(crate) plugin_window_ids: std::collections::BTreeMap<(TrackId, usize), egui::Id>,
    pub(crate) preset_comparisons: std::collections::BTreeMap<(TrackId, usize), app::PresetComparison>,
    pub(crate) preset_cycle: Option<app::PresetCycle>,
    last_rev: u64,
    fonts_ready: bool,
    fonts_installed: bool,
    /// Whether the system fonts are loaded next to the bundled ones; set before the first frame.
    system_fonts: bool,
    /// The palette last applied to the context (light?), so visuals are set only on a change.
    theme_applied: Option<bool>,
    /// Last panel host context, used to cancel renderer-owned gestures on explicit replacement.
    pub(crate) docking_context: Option<egui::Context>,
    /// The workspaces and panel specs the Edit and Mix docks show.
    pub(crate) docks: docking::LiveDocks,
    pub(crate) layout_history: windows::LayoutHistory,
    /// The framework dialogs (update check and prompt); they run once per pass after the app's own UI.
    pub framework_dialogs: craft_ui::dialog::DialogHost,
    /// Who SoundCraft is to the framework's components.
    pub(crate) framework_host: std::sync::Arc<craft_host::Host>,
    /// Transport simulation when there is no player (tests, offscreen renders).
    sim: Option<(Samples, Option<Samples>, Option<Range>)>,
    /// When Record last found nothing to record on, and why: the Record buttons show it for a moment.
    record_hint: Option<(f64, &'static str)>,
    pub quit_requested: bool,
    /// Reset floating-window positions next frame (Window › Arrange).
    pub arrange_request: bool,
    pub(crate) regular_tiling: Option<regular_windows::TileDirection>,
    /// Tracks whose automation was touched during this pass (Touch/Latch writing).
    touched: std::collections::HashSet<TrackId>,
    held_mutes: std::collections::BTreeMap<u64, MuteHold>,
    /// Proposed fader values, applied only to the monitor session until committed.
    volume_preview: Option<VolumePreview>,
    /// Latch controls prepared while stopped for the next playback pass.
    latch_primes: std::collections::BTreeSet<(u64, soundcraft_model::AutoParam)>,
    saved_latch_pass: Option<SavedLatchPass>,
    latched_curves: std::collections::BTreeMap<(TrackId, String), LatchedAutomation>,
    released_latch_pointer: Option<TrackId>,
    /// Selected start sample for the pending Latch write.
    latch_punch_at: Option<Samples>,
    /// Tracks that wrote at least one point in Write mode during the current pass.
    wrote_tracks: std::collections::HashSet<TrackId>,
    touch_volume: Option<TouchVolume>,
    vca_rides: std::collections::BTreeMap<TrackId, VcaRide>,
    trim_pass_tracks: std::collections::BTreeSet<TrackId>,
    trim_fader: Option<TrimFader>,
    plugin_param_drag: Option<PluginParamDrag>,
    /// Timeline spans written per track and lane, including returns to the old curve.
    written_automation: std::collections::BTreeMap<(u64, String), Vec<Range>>,
    /// One-shot endpoint for extending live automation when the transport stops.
    automation_write_end: Option<Samples>,
    /// Sends whose level was touched during this pass (Touch/Latch writing), as (track, slot).
    touched_sends: std::collections::HashSet<(TrackId, usize)>,
    /// Send pans touched this pass. A previous sample only exists during a continuous write.
    touched_send_pans: std::collections::HashMap<(TrackId, usize), Option<Samples>>,
    /// The pass's last point; `i64::MIN` after a stop or a jump, so the next point erases nothing it skipped.
    last_write_at: Samples,
    /// Last sample written to each type, reset independently when the type is disarmed.
    volume_write_at: Option<Samples>,
    send_write_at: Option<Samples>,
    /// Plugins changed in their editors whose state the session hasn't taken yet (see `editor_states_due`).
    editor_states: Vec<(TrackId, usize)>,
    /// One editor poll per host raw-input iteration, including a hidden logic-only iteration.
    /// A discarded layout pass must not mistake its already-drained queue for a gesture end.
    editor_poll_due: bool,
    /// Tests supply drained editor reports at the native polling boundary without an audio device.
    #[cfg(test)]
    editor_poll_fixture: Option<EditorPollFixture>,
    pub frame_ms: f32,
    last_frame: Option<f64>,
    last_meter_poll: f64,
    /// When a meter take last brought new audio blocks (uptime, seconds).
    last_meter_block: f64,
    /// Movies for the Video window and Video track (decoded in the background).
    pub video: video_track::VideoPool,
    #[cfg(not(target_arch = "wasm32"))]
    video_output: video_output::State,
    #[cfg(not(target_arch = "wasm32"))]
    network_surface: network_surface::State,
    #[cfg(not(target_arch = "wasm32"))]
    tempo_sync: tempo_sync::State,
    #[cfg(target_os = "linux")]
    sample_clock: sample_clock::State,
    /// The Bounce Mix in progress, rendered a slice per frame.
    pub bounce: Option<bounce::RunningBounce>,
    /// Audio files importing in the background (issue #597).
    pub imports: import::Imports,
    pub(crate) catalog_audio: catalog_audio::CatalogAudioResolver,
    /// Test-only: owns the process-wide palette lock while this app exists, so frames painted
    /// and colour assertions in one test can never straddle another test's palette change.
    #[cfg(test)]
    _palette_lock: theme::TestPaletteGuard,
    /// Test-only count of synthetic batches acknowledged by a pass that received their events.
    #[cfg(test)]
    synthetic_applied_batches: u32,
}

#[cfg(test)]
type EditorPollFixture = Box<dyn FnMut(&mut Vec<(TrackId, usize)>) -> (Vec<soundcraft_playback::EditorEdit>, soundcraft_playback::PluginStates)>;

#[cfg(test)]
mod tests;
