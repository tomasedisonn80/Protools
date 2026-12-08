//! SoundCraft / Setup › Preferences: the complete settings surface, including placeholders for features whose
//! underlying behaviour does not exist yet. A placeholder is never interactive: enabling a row
//! requires a real command and persistence policy first.

use crate::SoundApp;
use crate::theme::{ThemeMode, Tokens};
use egui::{Key, Modifiers, RichText, Stroke, vec2};
use serde_json::json;
use soundcraft_engine::{cmd::RecordLocks, io::MidiMergeRelease};
use soundcraft_model::metering::{ClearMode, HoldMode, MeterConfig, MeterKind};
use soundcraft_model::{FadeShape, TransportStep};

const HIDDEN_TRACK_NUMBERS_LABEL: &str = "Track Position Numbers Stay with Hidden Tracks";
const EDIT_FOLLOWS_CLIP_LIST_LABEL: &str = "Edit Selection Follows Clip List Selection";
const PREFERENCES_WINDOW_WIDTH: f32 = 900.0;
const PREFERENCES_WINDOW_HEIGHT: f32 = 945.0;
const PREFERENCES_BODY_HEIGHT: f32 = 800.0;
const PREFERENCES_SCREEN_MARGIN: f32 = 24.0;
const PREFERENCES_MIN_HEIGHT: f32 = 320.0;
pub(crate) const MAX_AUTOMATION_MATCH_MS: u32 = 10_000;

fn pinned_height_label(edit: &soundcraft_model::EditState) -> &'static str {
    let index = edit.value("view.pinned_track_height", 0.0).round().clamp(0.0, 7.0) as usize;
    ["Original", "Micro", "Mini", "Small", "Medium", "Large", "Jumbo", "Extreme"][index]
}

/// One of the pages exposed by the Preferences window, in shortcut order.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreferencesPage {
    #[default]
    Display,
    Operation,
    Editing,
    Mixing,
    Metering,
    Processing,
    Midi,
    Collaboration,
    Synchronization,
    /// AI Agents: the shared Agents page of the Craft apps, listed after the reference pages while
    /// this window takes agents and the suite's `AI-MCP` flag is on (the ArtCraft Launcher's switch
    /// decides; the page has no switch of its own). Not in [`Self::ALL`]: it has no page shortcut.
    Agents,
}

/// Controls when optional interface animation and decoration are reduced.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReduceVisualEffects {
    #[default]
    Never,
    Playback,
    Always,
}

impl ReduceVisualEffects {
    pub const ALL: [Self; 3] = [Self::Never, Self::Playback, Self::Always];

    /// Returns the text shown for this mode in preference selectors.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Never => "Never",
            Self::Playback => "Only During Playback",
            Self::Always => "Always",
        }
    }

    /// Returns the stable command and persistence identifier for this mode.
    pub const fn id(self) -> &'static str {
        match self {
            Self::Never => "never",
            Self::Playback => "playback",
            Self::Always => "always",
        }
    }

    /// Parses a command or persistence identifier into a visual-effects mode.
    pub fn parse(id: &str) -> Option<Self> {
        match id {
            "never" => Some(Self::Never),
            "playback" => Some(Self::Playback),
            "always" => Some(Self::Always),
            _ => None,
        }
    }
}

/// How the audio insert chooser groups the same installed effect catalog.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginMenuOrganization {
    #[default]
    Format,
    Category,
    Manufacturer,
    CategoryAndManufacturer,
}

impl PluginMenuOrganization {
    const ALL: [Self; 4] = [Self::Format, Self::Category, Self::Manufacturer, Self::CategoryAndManufacturer];

    const fn label(self) -> &'static str {
        match self {
            Self::Format => "Format",
            Self::Category => "Category",
            Self::Manufacturer => "Manufacturer",
            Self::CategoryAndManufacturer => "Category & Manufacturer",
        }
    }
}

/// Unit used to display and enter delay compensation without changing sample-based storage.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DelayTimeMode {
    #[default]
    Samples,
    Milliseconds,
}

impl DelayTimeMode {
    const ALL: [Self; 2] = [Self::Samples, Self::Milliseconds];

    const fn label(self) -> &'static str {
        match self {
            Self::Samples => "Samples",
            Self::Milliseconds => "Milliseconds",
        }
    }

    pub(crate) fn samples_per_unit(self, rate: u32) -> Option<f64> {
        match self {
            Self::Samples => Some(1.0),
            Self::Milliseconds => (rate != 0).then_some(f64::from(rate) / 1000.0),
        }
    }

    pub(crate) fn format_number(self, value: f64) -> String {
        match self {
            Self::Samples => format!("{value:.0}"),
            Self::Milliseconds => format!("{value:.3}").trim_end_matches('0').trim_end_matches('.').to_owned(),
        }
    }

    pub(crate) fn format_samples(self, samples: usize, rate: u32) -> String {
        match self {
            Self::Samples => crate::localized_format!("{} samples", samples),
            Self::Milliseconds => self.samples_per_unit(rate).map_or_else(
                || crate::localization::text("Unavailable").to_owned(),
                |scale| crate::localized_format!("{} ms", self.format_number(samples as f64 / scale)),
            ),
        }
    }
}

/// The level a send made in the Mix window starts at (Mixing › Sends Default to).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SendsDefault {
    // Stored and set (`ui.set`) with the same ids as `ui.sends_default` takes.
    #[default]
    #[serde(rename = "-inf")]
    NegativeInfinity,
    #[serde(rename = "0")]
    Unity,
}

impl SendsDefault {
    pub const ALL: [Self; 2] = [Self::NegativeInfinity, Self::Unity];

    /// Returns the text shown for this level in the preference selector.
    pub const fn label(self) -> &'static str {
        match self {
            Self::NegativeInfinity => "−∞ dB",
            Self::Unity => "0 dB",
        }
    }

    /// Returns the stable command and persistence identifier for this level.
    pub const fn id(self) -> &'static str {
        match self {
            Self::NegativeInfinity => "-inf",
            Self::Unity => "0",
        }
    }

    /// Parses a command or persistence identifier into a default send level.
    pub fn parse(id: &str) -> Option<Self> {
        match id {
            "-inf" => Some(Self::NegativeInfinity),
            "0" => Some(Self::Unity),
            _ => None,
        }
    }

    /// The send level in dB; −∞ is the mixer's -144 dB floor.
    pub const fn level_db(self) -> f32 {
        match self {
            Self::NegativeInfinity => -144.0,
            Self::Unity => 0.0,
        }
    }
}

/// The mode a track enters when it stops writing in Write mode.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AfterWrite {
    Touch,
    Latch,
    #[default]
    NoChange,
}

/// When a volume trim pass joins the main fader automation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrimCoalesce {
    AfterPass,
    ExitTrim,
    #[default]
    Manual,
}

impl TrimCoalesce {
    const ALL: [Self; 3] = [Self::AfterPass, Self::ExitTrim, Self::Manual];

    const fn label(self) -> &'static str {
        match self {
            Self::AfterPass => "After Every Pass",
            Self::ExitTrim => "On Exiting Trim Mode",
            Self::Manual => "Manually",
        }
    }
}

/// The action taken when double-clicking an audio clip with an ordinary editing tool.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioClipDoubleClick {
    #[default]
    Select,
    NameDialog,
    ClipEffects,
}

impl AudioClipDoubleClick {
    const ALL: [Self; 3] = [Self::Select, Self::NameDialog, Self::ClipEffects];

    const fn label(self) -> &'static str {
        match self {
            Self::Select => "Select Clip",
            Self::NameDialog => "Name Dialog",
            Self::ClipEffects => "Clip Effects",
        }
    }
}

impl AfterWrite {
    const ALL: [Self; 3] = [Self::Touch, Self::Latch, Self::NoChange];

    const fn label(self) -> &'static str {
        match self {
            Self::Touch => "Touch",
            Self::Latch => "Latch",
            Self::NoChange => "No Change",
        }
    }

    pub(crate) const fn mode(self) -> Option<soundcraft_model::AutomationMode> {
        use soundcraft_model::AutomationMode;
        match self {
            Self::Touch => Some(AutomationMode::Touch),
            Self::Latch => Some(AutomationMode::Latch),
            Self::NoChange => None,
        }
    }
}

impl PreferencesPage {
    pub const ALL: [Self; 9] = [
        Self::Display,
        Self::Operation,
        Self::Editing,
        Self::Mixing,
        Self::Metering,
        Self::Processing,
        Self::Midi,
        Self::Collaboration,
        Self::Synchronization,
    ];

    /// Returns the page title shown in the tab strip.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Display => "Display",
            Self::Operation => "Operation",
            Self::Editing => "Editing",
            Self::Mixing => "Mixing",
            Self::Metering => "Metering",
            Self::Processing => "Processing",
            Self::Midi => "MIDI",
            Self::Collaboration => "Collaboration",
            Self::Synchronization => "Synchronization",
            Self::Agents => "AI Agents",
        }
    }

    /// Returns the static section catalog belonging to this page.
    const fn sections(self) -> &'static [Section] {
        match self {
            Self::Display => DISPLAY,
            Self::Operation => OPERATION,
            Self::Editing => EDITING,
            Self::Mixing => MIXING,
            Self::Metering => METERING,
            Self::Processing => PROCESSING,
            Self::Midi => MIDI,
            Self::Collaboration => COLLABORATION,
            Self::Synchronization => SYNCHRONIZATION,
            // Drawn whole by the shared Agents page (`agents_page`).
            Self::Agents => &[],
        }
    }
}

/// Application-level choices used when entering Zoom Toggle.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ZoomToggleSettings {
    pub last_scale: bool,
    pub collapse_range: bool,
    pub waveforms_and_notes: bool,
    pub separate_grid: bool,
    pub follow_selection: bool,
}

/// Per-installation settings for scheduled and numbered session history.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CheckpointPreferences {
    pub enabled: bool,
    pub minutes: u32,
    pub keep_backups: usize,
}

impl CheckpointPreferences {
    pub(crate) const MAX_MINUTES: u32 = 24 * 60;
}

impl Default for CheckpointPreferences {
    fn default() -> Self {
        Self { enabled: false, minutes: 5, keep_backups: soundcraft_engine::io::DEFAULT_SESSION_BACKUP_LIMIT }
    }
}

/// Values edited in the window before the user applies or cancels them.
fn default_track_elastic(app: &SoundApp) -> &'static str {
    soundcraft_engine::feature_names::ELASTIC_ALGORITHMS.into_iter().find(|id| *id == app.ui.new_audio_tracks_elastic).unwrap_or("none")
}

#[derive(Debug, Clone, Copy)]
struct PreferencesDraft {
    can_save_logs: bool,
    save_logs_requested: bool,
    can_choose_cache_folder: bool,
    choose_cache_requested: bool,
    theme: ThemeMode,
    reduce_visual_effects: ReduceVisualEffects,
    tooltips: crate::widgets::TooltipSettings,
    undo_levels: usize,
    auto_name_separated_clips: bool,
    preserve_fades_when_editing: bool,
    sliced_loop_fade_ms: f64,
    sliced_loop_fade_shape: FadeShape,
    auto_name_memory_locations: bool,
    auto_marker_color: bool,
    clip_gain_nudge_db: f64,
    audio_clip_double_click: AudioClipDoubleClick,
    midi_clip_double_click_separate: bool,
    midi_controller_pencil_ms: u16,
    midi_merge_release: MidiMergeRelease,
    global_midi_playback_offset: i64,
    clip_auto_fade_ms: f64,
    video_accelerate: bool,
    new_tracks_tick_timebase: bool,
    new_audio_tracks_elastic: &'static str,
    new_playlists_at_top: bool,
    show_target_playlists_after_send: bool,
    auto_click_track: bool,
    clear_range_on_musical_editor_open: bool,
    keep_hidden_track_numbers: bool,
    convert_imported_wav_to_bwf: bool,
    english_automatic_names: bool,
    edit_selection_follows_clip_list: bool,
    sends_default: SendsDefault,
    show_send_assignment_meter: bool,
    meter: MeterConfig,
    plugin_menu_organization: PluginMenuOrganization,
    default_eq: Option<&'static str>,
    default_dynamics: Option<&'static str>,
    absolute_group_pan: bool,
    delay_time_mode: DelayTimeMode,
    zoom_toggle: ZoomToggleSettings,
    edit_length_seconds: u32,
    pinned_area_auto_fit: bool,
    pinned_track_height: &'static str,
    track_color_rule: &'static str,
    clip_color_rule: &'static str,
    wheel_scroll_snap: bool,
    fast_nav_latch: bool,
    fast_nav_speed: f64,
    overlap_editing: bool,
    overlap_recording: bool,
    loop_take_playlists: bool,
    punch_crossfade_ms: f64,
    dpe_min_length_minutes: f64,
    record_input_delay: i64,
    midi_record_offset: i64,
    release_input_on_disarm: bool,
    record_locks: RecordLocks,
    after_write: AfterWrite,
    trim_coalesce: TrimCoalesce,
    include_sends_in_trim: bool,
    automation_match_ms: u32,
    allow_latch_prime_in_stop: bool,
    enable_automation_in_record: bool,
    console_monitor_indicators: bool,
    mute_armed_while_stopped: bool,
    noise_burst_protection: bool,
    thin_automation_after_pass: bool,
    auto_arm_plugin_automation: bool,
    automation_thin_tolerance: f32,
    transport_step: TransportStep,
    checkpoints: CheckpointPreferences,
    launcher_at_startup: bool,
    launcher_after_close: bool,
    launcher_at_startup_edited: bool,
    launcher_after_close_edited: bool,
    theme_edited: bool,
    reduce_visual_effects_edited: bool,
    function_tooltips_edited: bool,
    detailed_tooltips_edited: bool,
    undo_levels_edited: bool,
    auto_name_separated_clips_edited: bool,
    preserve_fades_when_editing_edited: bool,
    auto_name_memory_locations_edited: bool,
    auto_marker_color_edited: bool,
    clip_gain_nudge_edited: bool,
    audio_clip_double_click_edited: bool,
    midi_clip_double_click_separate_edited: bool,
    midi_controller_pencil_ms_edited: bool,
    midi_merge_release_edited: bool,
    global_midi_playback_offset_edited: bool,
    clip_auto_fade_edited: bool,
    new_tracks_tick_timebase_edited: bool,
    new_audio_tracks_elastic_edited: bool,
    new_playlists_at_top_edited: bool,
    show_target_playlists_after_send_edited: bool,
    auto_click_track_edited: bool,
    clear_range_on_musical_editor_open_edited: bool,
    keep_hidden_track_numbers_edited: bool,
    convert_imported_wav_to_bwf_edited: bool,
    english_automatic_names_edited: bool,
    edit_selection_follows_clip_list_edited: bool,
    sends_default_edited: bool,
    send_assignment_meter_edited: bool,
    meter_edited: bool,
    plugin_menu_organization_edited: bool,
    default_eq_edited: bool,
    default_dynamics_edited: bool,
    absolute_group_pan_edited: bool,
    delay_time_mode_edited: bool,
    last_zoom_scale_edited: bool,
    collapse_zoom_range_edited: bool,
    zoom_track_view_edited: bool,
    separate_zoom_grid_edited: bool,
    follow_zoom_selection_edited: bool,
    edit_length_edited: bool,
    pinned_area_auto_fit_edited: bool,
    pinned_track_height_edited: bool,
    track_color_rule_edited: bool,
    clip_color_rule_edited: bool,
    wheel_scroll_snap_edited: bool,
    fast_nav_latch_edited: bool,
    fast_nav_speed_edited: bool,
    overlap_editing_edited: bool,
    overlap_recording_edited: bool,
    loop_take_playlists_edited: bool,
    punch_crossfade_edited: bool,
    dpe_min_length_edited: bool,
    record_input_delay_edited: bool,
    midi_record_offset_edited: bool,
    release_input_edited: bool,
    record_locks_edited: bool,
    after_write_edited: bool,
    trim_coalesce_edited: bool,
    include_sends_in_trim_edited: bool,
    automation_match_edited: bool,
    allow_latch_prime_edited: bool,
    automation_in_record_edited: bool,
    console_monitor_indicators_edited: bool,
    mute_armed_while_stopped_edited: bool,
    noise_burst_protection_edited: bool,
    thin_automation_edited: bool,
    auto_arm_plugin_automation_edited: bool,
    automation_thin_tolerance_edited: bool,
    transport_step_edited: bool,
    checkpoints_edited: bool,
}

impl PreferencesDraft {
    /// Starts a clean draft from the current live settings.
    fn from_live(app: &SoundApp) -> Self {
        Self {
            can_save_logs: app.services.save_logs.is_some() && app.services.pick_save.is_some(),
            save_logs_requested: false,
            can_choose_cache_folder: !cfg!(target_arch = "wasm32") && app.services.pick_folder.is_some(),
            choose_cache_requested: false,
            theme: app.ui.theme,
            reduce_visual_effects: app.ui.reduce_visual_effects,
            tooltips: app.ui.tooltips,
            undo_levels: app.ui.undo_levels,
            auto_name_separated_clips: app.ui.auto_name_separated_clips,
            preserve_fades_when_editing: app.ui.preserve_fades_when_editing,
            sliced_loop_fade_ms: app.ui.sliced_loop_fade_ms,
            sliced_loop_fade_shape: app.ui.sliced_loop_fade_shape,
            auto_name_memory_locations: app.ui.auto_name_memory_locations,
            auto_marker_color: app.ui.auto_marker_color,
            clip_gain_nudge_db: app.ui.clip_gain_nudge_db,
            audio_clip_double_click: app.ui.audio_clip_double_click,
            midi_clip_double_click_separate: app.ui.midi_clip_double_click_separate,
            midi_controller_pencil_ms: app.ui.midi_controller_pencil_ms,
            midi_merge_release: MidiMergeRelease::of(&app.engine.session().edit),
            global_midi_playback_offset: soundcraft_mix::global_midi_playback_offset(app.engine.session()),
            clip_auto_fade_ms: soundcraft_mix::automatic_clip_fade_ms(app.engine.session()),
            video_accelerate: app.ui.video_accelerate,
            new_tracks_tick_timebase: app.ui.new_tracks_tick_timebase,
            new_audio_tracks_elastic: default_track_elastic(app),
            new_playlists_at_top: app.ui.new_playlists_at_top,
            show_target_playlists_after_send: app.ui.show_target_playlists_after_send,
            auto_click_track: app.ui.auto_click_track,
            clear_range_on_musical_editor_open: app.ui.clear_range_on_musical_editor_open,
            keep_hidden_track_numbers: app.ui.keep_hidden_track_numbers,
            convert_imported_wav_to_bwf: app.ui.convert_imported_wav_to_bwf,
            english_automatic_names: app.ui.english_automatic_names,
            edit_selection_follows_clip_list: app.ui.edit_selection_follows_clip_list,
            sends_default: app.ui.sends_default,
            show_send_assignment_meter: app.ui.show_send_assignment_meter,
            meter: MeterConfig::from_edit(&app.engine.session().edit),
            plugin_menu_organization: app.ui.plugin_menu_organization,
            default_eq: default_effect(app.ui.default_eq.as_deref(), soundcraft_dsp::Category::Eq).map(|effect| effect.id),
            default_dynamics: default_effect(app.ui.default_dynamics.as_deref(), soundcraft_dsp::Category::Dynamics).map(|effect| effect.id),
            absolute_group_pan: app.ui.absolute_group_pan,
            delay_time_mode: app.ui.delay_time_mode,
            zoom_toggle: app.ui.zoom_toggle,
            edit_length_seconds: app.ui.edit_length_seconds,
            pinned_area_auto_fit: app.ui.pinned_area_auto_fit,
            pinned_track_height: pinned_height_label(&app.engine.session().edit),
            track_color_rule: if app.engine.session().edit.flag("view.track_color_rule.type") { "Track Type" } else { "Track Order" },
            clip_color_rule: if app.engine.session().edit.flag("view.clip_color_rule.source") { "Source" } else { "Track Color" },
            wheel_scroll_snap: app.engine.session().edit.flag("view.wheel_scroll_snaps_to_track"),
            fast_nav_latch: app.engine.session().edit.flag("transport.fast_navigation_latched"),
            fast_nav_speed: app.engine.session().edit.value("transport.fast_navigation_percent", 300.0),
            overlap_editing: app.engine.session().edit.flag(soundcraft_engine::edit::PRESERVE_OVERLAP_EDIT),
            overlap_recording: app.engine.session().edit.flag(soundcraft_engine::edit::PRESERVE_OVERLAP_RECORD),
            loop_take_playlists: !app.engine.session().edit.flag("options.loop_takes_single_playlist"),
            punch_crossfade_ms: app.engine.session().edit.value("edit.punch_crossfade_samples", 0.0) / app.engine.session().sample_rate.as_f64()
                * 1000.0,
            dpe_min_length_minutes: app.engine.session().edit.value("options.dpe_min_length_samples", 0.0)
                / app.engine.session().sample_rate.as_f64()
                / 60.0,
            record_input_delay: soundcraft_engine::io::input_delay(app.engine.session()),
            midi_record_offset: soundcraft_engine::io::record_offset(&app.engine.session().edit),
            release_input_on_disarm: app.ui.release_input_on_disarm,
            record_locks: RecordLocks::of(&app.engine.session().edit),
            after_write: app.ui.after_write,
            trim_coalesce: app.ui.trim_coalesce,
            include_sends_in_trim: app.ui.include_sends_in_trim,
            automation_match_ms: app.ui.automation_match_ms,
            allow_latch_prime_in_stop: app.ui.allow_latch_prime_in_stop,
            enable_automation_in_record: app.ui.enable_automation_in_record,
            console_monitor_indicators: app.ui.console_monitor_indicators,
            mute_armed_while_stopped: app.ui.mute_armed_while_stopped,
            noise_burst_protection: app.ui.noise_burst_protection,
            thin_automation_after_pass: app.ui.thin_automation_after_pass,
            auto_arm_plugin_automation: app.ui.auto_arm_plugin_automation,
            automation_thin_tolerance: app.ui.automation_thin_tolerance,
            transport_step: TransportStep::for_session(app.engine.session()),
            checkpoints: app.ui.historical_checkpoints,
            launcher_at_startup: app.ui.launcher_at_startup,
            launcher_after_close: app.ui.launcher_after_close,
            launcher_at_startup_edited: false,
            launcher_after_close_edited: false,
            theme_edited: false,
            reduce_visual_effects_edited: false,
            function_tooltips_edited: false,
            detailed_tooltips_edited: false,
            undo_levels_edited: false,
            auto_name_separated_clips_edited: false,
            preserve_fades_when_editing_edited: false,
            auto_name_memory_locations_edited: false,
            auto_marker_color_edited: false,
            clip_gain_nudge_edited: false,
            audio_clip_double_click_edited: false,
            midi_clip_double_click_separate_edited: false,
            midi_controller_pencil_ms_edited: false,
            midi_merge_release_edited: false,
            global_midi_playback_offset_edited: false,
            clip_auto_fade_edited: false,
            new_tracks_tick_timebase_edited: false,
            new_audio_tracks_elastic_edited: false,
            new_playlists_at_top_edited: false,
            show_target_playlists_after_send_edited: false,
            auto_click_track_edited: false,
            clear_range_on_musical_editor_open_edited: false,
            keep_hidden_track_numbers_edited: false,
            convert_imported_wav_to_bwf_edited: false,
            english_automatic_names_edited: false,
            edit_selection_follows_clip_list_edited: false,
            sends_default_edited: false,
            send_assignment_meter_edited: false,
            meter_edited: false,
            plugin_menu_organization_edited: false,
            default_eq_edited: false,
            default_dynamics_edited: false,
            absolute_group_pan_edited: false,
            delay_time_mode_edited: false,
            last_zoom_scale_edited: false,
            collapse_zoom_range_edited: false,
            zoom_track_view_edited: false,
            separate_zoom_grid_edited: false,
            follow_zoom_selection_edited: false,
            edit_length_edited: false,
            pinned_area_auto_fit_edited: false,
            pinned_track_height_edited: false,
            track_color_rule_edited: false,
            clip_color_rule_edited: false,
            wheel_scroll_snap_edited: false,
            fast_nav_latch_edited: false,
            fast_nav_speed_edited: false,
            overlap_editing_edited: false,
            overlap_recording_edited: false,
            loop_take_playlists_edited: false,
            punch_crossfade_edited: false,
            dpe_min_length_edited: false,
            record_input_delay_edited: false,
            midi_record_offset_edited: false,
            release_input_edited: false,
            record_locks_edited: false,
            after_write_edited: false,
            trim_coalesce_edited: false,
            include_sends_in_trim_edited: false,
            automation_match_edited: false,
            allow_latch_prime_edited: false,
            automation_in_record_edited: false,
            console_monitor_indicators_edited: false,
            mute_armed_while_stopped_edited: false,
            noise_burst_protection_edited: false,
            thin_automation_edited: false,
            auto_arm_plugin_automation_edited: false,
            automation_thin_tolerance_edited: false,
            transport_step_edited: false,
            checkpoints_edited: false,
        }
    }

    /// Pulls in a scripted meter profile unless this window edited it.
    fn sync_unedited_meter(&mut self, app: &SoundApp) {
        if !self.meter_edited {
            self.meter = MeterConfig::from_edit(&app.engine.session().edit);
        }
    }

    /// Startup and history preferences that no other sync group owns.
    fn sync_unedited_startup(&mut self, app: &SoundApp) {
        if !self.checkpoints_edited {
            self.checkpoints = app.ui.historical_checkpoints;
        }
        if !self.launcher_at_startup_edited {
            self.launcher_at_startup = app.ui.launcher_at_startup;
        }
    }

    /// Pulls in scripted setting changes while retaining fields edited in this window.
    fn sync_unedited_from_live(&mut self, app: &SoundApp) {
        self.sync_unedited_meter(app);
        if !self.theme_edited {
            self.theme = app.ui.theme;
        }
        if !self.reduce_visual_effects_edited {
            self.reduce_visual_effects = app.ui.reduce_visual_effects;
        }
        if !self.function_tooltips_edited {
            self.tooltips.functions = app.ui.tooltips.functions;
        }
        if !self.detailed_tooltips_edited {
            self.tooltips.details = app.ui.tooltips.details;
        }
        if !self.undo_levels_edited {
            self.undo_levels = app.ui.undo_levels;
        }
        if !self.auto_name_separated_clips_edited {
            self.auto_name_separated_clips = app.ui.auto_name_separated_clips;
        }
        if !self.preserve_fades_when_editing_edited {
            self.preserve_fades_when_editing = app.ui.preserve_fades_when_editing;
        }
        if !self.auto_name_memory_locations_edited {
            self.auto_name_memory_locations = app.ui.auto_name_memory_locations;
        }
        if !self.auto_marker_color_edited {
            self.auto_marker_color = app.ui.auto_marker_color;
        }
        if !self.clip_gain_nudge_edited {
            self.clip_gain_nudge_db = app.ui.clip_gain_nudge_db;
        }
        if !self.audio_clip_double_click_edited {
            self.audio_clip_double_click = app.ui.audio_clip_double_click;
        }
        if !self.midi_controller_pencil_ms_edited {
            self.midi_controller_pencil_ms = app.ui.midi_controller_pencil_ms;
        }
        if !self.clip_auto_fade_edited {
            self.clip_auto_fade_ms = soundcraft_mix::automatic_clip_fade_ms(app.engine.session());
        }
        if !self.global_midi_playback_offset_edited {
            self.global_midi_playback_offset = soundcraft_mix::global_midi_playback_offset(app.engine.session());
        }
        if !self.midi_merge_release_edited {
            self.midi_merge_release = MidiMergeRelease::of(&app.engine.session().edit);
        }
        if !self.midi_clip_double_click_separate_edited {
            self.midi_clip_double_click_separate = app.ui.midi_clip_double_click_separate;
        }
        if !self.new_tracks_tick_timebase_edited {
            self.new_tracks_tick_timebase = app.ui.new_tracks_tick_timebase;
        }
        if !self.new_audio_tracks_elastic_edited {
            self.new_audio_tracks_elastic = default_track_elastic(app);
        }
        if !self.new_playlists_at_top_edited {
            self.new_playlists_at_top = app.ui.new_playlists_at_top;
        }
        if !self.show_target_playlists_after_send_edited {
            self.show_target_playlists_after_send = app.ui.show_target_playlists_after_send;
        }
        if !self.auto_click_track_edited {
            self.auto_click_track = app.ui.auto_click_track;
        }
        if !self.clear_range_on_musical_editor_open_edited {
            self.clear_range_on_musical_editor_open = app.ui.clear_range_on_musical_editor_open;
        }
        if !self.english_automatic_names_edited {
            self.english_automatic_names = app.ui.english_automatic_names;
        }
        if !self.convert_imported_wav_to_bwf_edited {
            self.convert_imported_wav_to_bwf = app.ui.convert_imported_wav_to_bwf;
        }
        if !self.keep_hidden_track_numbers_edited {
            self.keep_hidden_track_numbers = app.ui.keep_hidden_track_numbers;
        }
        if !self.edit_selection_follows_clip_list_edited {
            self.edit_selection_follows_clip_list = app.ui.edit_selection_follows_clip_list;
        }
        self.sync_unedited_mixing(&app.ui);
        self.sync_unedited_edit_view(&app.ui);
        let hz = app.engine.session().sample_rate.as_f64();
        self.sync_unedited_layout(&app.engine.session().edit, hz);
        self.sync_unedited_playback(app);
        self.sync_unedited_startup(app);
        if !self.launcher_after_close_edited {
            self.launcher_after_close = app.ui.launcher_after_close;
        }
        if !self.transport_step_edited {
            self.transport_step = TransportStep::for_session(app.engine.session());
        }
    }

    fn sync_unedited_mixing(&mut self, live: &crate::UiState) {
        if !self.absolute_group_pan_edited {
            self.absolute_group_pan = live.absolute_group_pan;
        }
        if !self.plugin_menu_organization_edited {
            self.plugin_menu_organization = live.plugin_menu_organization;
        }
        if !self.default_eq_edited {
            self.default_eq = default_effect(live.default_eq.as_deref(), soundcraft_dsp::Category::Eq).map(|effect| effect.id);
        }
        if !self.default_dynamics_edited {
            self.default_dynamics = default_effect(live.default_dynamics.as_deref(), soundcraft_dsp::Category::Dynamics).map(|effect| effect.id);
        }
        if !self.sends_default_edited {
            self.sends_default = live.sends_default;
        }
        if !self.send_assignment_meter_edited {
            self.show_send_assignment_meter = live.show_send_assignment_meter;
        }
    }

    fn sync_unedited_edit_view(&mut self, live: &crate::UiState) {
        if !self.last_zoom_scale_edited {
            self.zoom_toggle.last_scale = live.zoom_toggle.last_scale;
        }
        if !self.collapse_zoom_range_edited {
            self.zoom_toggle.collapse_range = live.zoom_toggle.collapse_range;
        }
        if !self.zoom_track_view_edited {
            self.zoom_toggle.waveforms_and_notes = live.zoom_toggle.waveforms_and_notes;
        }
        if !self.separate_zoom_grid_edited {
            self.zoom_toggle.separate_grid = live.zoom_toggle.separate_grid;
        }
        if !self.follow_zoom_selection_edited {
            self.zoom_toggle.follow_selection = live.zoom_toggle.follow_selection;
        }
        if !self.edit_length_edited {
            self.edit_length_seconds = live.edit_length_seconds;
        }
        if !self.pinned_area_auto_fit_edited {
            self.pinned_area_auto_fit = live.pinned_area_auto_fit;
        }
    }

    fn sync_unedited_layout(&mut self, edit: &soundcraft_model::EditState, hz: f64) {
        if !self.pinned_track_height_edited {
            self.pinned_track_height = pinned_height_label(edit);
        }
        if !self.wheel_scroll_snap_edited {
            self.wheel_scroll_snap = edit.flag("view.wheel_scroll_snaps_to_track");
        }
        if !self.fast_nav_latch_edited {
            self.fast_nav_latch = edit.flag("transport.fast_navigation_latched");
        }
        if !self.fast_nav_speed_edited {
            self.fast_nav_speed = edit.value("transport.fast_navigation_percent", 300.0);
        }
        if !self.track_color_rule_edited {
            self.track_color_rule = if edit.flag("view.track_color_rule.type") { "Track Type" } else { "Track Order" };
        }
        if !self.clip_color_rule_edited {
            self.clip_color_rule = if edit.flag("view.clip_color_rule.source") { "Source" } else { "Track Color" };
        }
        if !self.overlap_editing_edited {
            self.overlap_editing = edit.flag(soundcraft_engine::edit::PRESERVE_OVERLAP_EDIT);
        }
        if !self.overlap_recording_edited {
            self.overlap_recording = edit.flag(soundcraft_engine::edit::PRESERVE_OVERLAP_RECORD);
        }
        if !self.loop_take_playlists_edited {
            self.loop_take_playlists = !edit.flag("options.loop_takes_single_playlist");
        }
        if !self.punch_crossfade_edited {
            self.punch_crossfade_ms = edit.value("edit.punch_crossfade_samples", 0.0) / hz * 1000.0;
        }
        if !self.dpe_min_length_edited {
            self.dpe_min_length_minutes = edit.value("options.dpe_min_length_samples", 0.0) / hz / 60.0;
        }
        if !self.record_input_delay_edited {
            self.record_input_delay = edit.value(soundcraft_engine::io::INPUT_DELAY_KEY, 0.0).clamp(0.0, 10_000_000.0) as i64;
        }
        if !self.midi_record_offset_edited {
            self.midi_record_offset = edit.value(soundcraft_engine::io::RECORD_OFFSET_KEY, 0.0).clamp(-10_000_000.0, 10_000_000.0) as i64;
        }
    }

    fn sync_unedited_playback(&mut self, app: &SoundApp) {
        let live = &app.ui;
        if !self.delay_time_mode_edited {
            self.delay_time_mode = live.delay_time_mode;
        }
        if !self.noise_burst_protection_edited {
            self.noise_burst_protection = live.noise_burst_protection;
        }
        if !self.mute_armed_while_stopped_edited {
            self.mute_armed_while_stopped = live.mute_armed_while_stopped;
        }
        if !self.console_monitor_indicators_edited {
            self.console_monitor_indicators = live.console_monitor_indicators;
        }
        if !self.record_locks_edited {
            self.record_locks = RecordLocks::of(&app.engine.session().edit);
        }
        if !self.release_input_edited {
            self.release_input_on_disarm = live.release_input_on_disarm;
        }
        if !self.after_write_edited {
            self.after_write = live.after_write;
        }
        if !self.trim_coalesce_edited {
            self.trim_coalesce = live.trim_coalesce;
        }
        if !self.include_sends_in_trim_edited {
            self.include_sends_in_trim = live.include_sends_in_trim;
        }
        if !self.automation_match_edited {
            self.automation_match_ms = live.automation_match_ms;
        }
        if !self.allow_latch_prime_edited {
            self.allow_latch_prime_in_stop = live.allow_latch_prime_in_stop;
        }
        if !self.automation_in_record_edited {
            self.enable_automation_in_record = live.enable_automation_in_record;
        }
        if !self.thin_automation_edited {
            self.thin_automation_after_pass = live.thin_automation_after_pass;
        }
        if !self.auto_arm_plugin_automation_edited {
            self.auto_arm_plugin_automation = live.auto_arm_plugin_automation;
        }
        if !self.automation_thin_tolerance_edited {
            self.automation_thin_tolerance = live.automation_thin_tolerance;
        }
    }

    /// Remembers which values the user changed during the current UI frame.
    fn remember_user_edits(&mut self, before: Self) {
        self.theme_edited |= self.theme != before.theme;
        self.reduce_visual_effects_edited |= self.reduce_visual_effects != before.reduce_visual_effects;
        self.function_tooltips_edited |= self.tooltips.functions != before.tooltips.functions;
        self.detailed_tooltips_edited |= self.tooltips.details != before.tooltips.details;
        self.undo_levels_edited |= self.undo_levels != before.undo_levels;
        self.auto_name_separated_clips_edited |= self.auto_name_separated_clips != before.auto_name_separated_clips;
        self.preserve_fades_when_editing_edited |= self.preserve_fades_when_editing != before.preserve_fades_when_editing;
        self.auto_name_memory_locations_edited |= self.auto_name_memory_locations != before.auto_name_memory_locations;
        self.auto_marker_color_edited |= self.auto_marker_color != before.auto_marker_color;
        self.clip_gain_nudge_edited |= self.clip_gain_nudge_db != before.clip_gain_nudge_db;
        self.audio_clip_double_click_edited |= self.audio_clip_double_click != before.audio_clip_double_click;
        self.midi_controller_pencil_ms_edited |= self.midi_controller_pencil_ms != before.midi_controller_pencil_ms;
        self.global_midi_playback_offset_edited |= self.global_midi_playback_offset != before.global_midi_playback_offset;
        self.clip_auto_fade_edited |= self.clip_auto_fade_ms != before.clip_auto_fade_ms;
        self.midi_merge_release_edited |= self.midi_merge_release != before.midi_merge_release;
        self.midi_clip_double_click_separate_edited |= self.midi_clip_double_click_separate != before.midi_clip_double_click_separate;
        self.new_tracks_tick_timebase_edited |= self.new_tracks_tick_timebase != before.new_tracks_tick_timebase;
        self.new_audio_tracks_elastic_edited |= self.new_audio_tracks_elastic != before.new_audio_tracks_elastic;
        self.new_playlists_at_top_edited |= self.new_playlists_at_top != before.new_playlists_at_top;
        self.show_target_playlists_after_send_edited |= self.show_target_playlists_after_send != before.show_target_playlists_after_send;
        self.auto_click_track_edited |= self.auto_click_track != before.auto_click_track;
        self.clear_range_on_musical_editor_open_edited |= self.clear_range_on_musical_editor_open != before.clear_range_on_musical_editor_open;
        self.english_automatic_names_edited |= self.english_automatic_names != before.english_automatic_names;
        self.convert_imported_wav_to_bwf_edited |= self.convert_imported_wav_to_bwf != before.convert_imported_wav_to_bwf;
        self.keep_hidden_track_numbers_edited |= self.keep_hidden_track_numbers != before.keep_hidden_track_numbers;
        self.edit_selection_follows_clip_list_edited |= self.edit_selection_follows_clip_list != before.edit_selection_follows_clip_list;
        self.absolute_group_pan_edited |= self.absolute_group_pan != before.absolute_group_pan;
        self.delay_time_mode_edited |= self.delay_time_mode != before.delay_time_mode;
        self.sends_default_edited |= self.sends_default != before.sends_default;
        self.send_assignment_meter_edited |= self.show_send_assignment_meter != before.show_send_assignment_meter;
        self.meter_edited |= self.meter != before.meter;
        self.plugin_menu_organization_edited |= self.plugin_menu_organization != before.plugin_menu_organization;
        self.default_eq_edited |= self.default_eq != before.default_eq;
        self.default_dynamics_edited |= self.default_dynamics != before.default_dynamics;
        self.last_zoom_scale_edited |= self.zoom_toggle.last_scale != before.zoom_toggle.last_scale;
        self.collapse_zoom_range_edited |= self.zoom_toggle.collapse_range != before.zoom_toggle.collapse_range;
        self.zoom_track_view_edited |= self.zoom_toggle.waveforms_and_notes != before.zoom_toggle.waveforms_and_notes;
        self.separate_zoom_grid_edited |= self.zoom_toggle.separate_grid != before.zoom_toggle.separate_grid;
        self.follow_zoom_selection_edited |= self.zoom_toggle.follow_selection != before.zoom_toggle.follow_selection;
        self.edit_length_edited |= self.edit_length_seconds != before.edit_length_seconds;
        self.pinned_area_auto_fit_edited |= self.pinned_area_auto_fit != before.pinned_area_auto_fit;
        self.pinned_track_height_edited |= self.pinned_track_height != before.pinned_track_height;
        self.track_color_rule_edited |= self.track_color_rule != before.track_color_rule;
        self.clip_color_rule_edited |= self.clip_color_rule != before.clip_color_rule;
        self.wheel_scroll_snap_edited |= self.wheel_scroll_snap != before.wheel_scroll_snap;
        self.fast_nav_latch_edited |= self.fast_nav_latch != before.fast_nav_latch;
        self.fast_nav_speed_edited |= self.fast_nav_speed != before.fast_nav_speed;
        self.noise_burst_protection_edited |= self.noise_burst_protection != before.noise_burst_protection;
        self.mute_armed_while_stopped_edited |= self.mute_armed_while_stopped != before.mute_armed_while_stopped;
        self.console_monitor_indicators_edited |= self.console_monitor_indicators != before.console_monitor_indicators;
        self.record_locks_edited |= self.record_locks != before.record_locks;
        self.release_input_edited |= self.release_input_on_disarm != before.release_input_on_disarm;
        self.after_write_edited |= self.after_write != before.after_write;
        self.trim_coalesce_edited |= self.trim_coalesce != before.trim_coalesce;
        self.include_sends_in_trim_edited |= self.include_sends_in_trim != before.include_sends_in_trim;
        self.automation_match_edited |= self.automation_match_ms != before.automation_match_ms;
        self.allow_latch_prime_edited |= self.allow_latch_prime_in_stop != before.allow_latch_prime_in_stop;
        self.automation_in_record_edited |= self.enable_automation_in_record != before.enable_automation_in_record;
        self.thin_automation_edited |= self.thin_automation_after_pass != before.thin_automation_after_pass;
        self.auto_arm_plugin_automation_edited |= self.auto_arm_plugin_automation != before.auto_arm_plugin_automation;
        self.automation_thin_tolerance_edited |= self.automation_thin_tolerance != before.automation_thin_tolerance;
        self.transport_step_edited |= self.transport_step != before.transport_step;
        self.checkpoints_edited |= self.checkpoints != before.checkpoints;
        self.launcher_at_startup_edited |= self.launcher_at_startup != before.launcher_at_startup;
        self.launcher_after_close_edited |= self.launcher_after_close != before.launcher_after_close;
    }
}

pub(crate) fn default_effect(plugin: Option<&str>, category: soundcraft_dsp::Category) -> Option<&'static soundcraft_dsp::PluginInfo> {
    soundcraft_dsp::plugin_info(plugin?).filter(|effect| !effect.is_instrument && effect.category == category)
}

fn effect_choice(ui: &mut egui::Ui, id: egui::Id, label: &str, category: soundcraft_dsp::Category, selected: &mut Option<&'static str>) {
    let text = crate::localization::text;
    let name = default_effect(*selected, category).map_or("None", |effect| effect.name);
    egui::ComboBox::new(id, text(label)).selected_text(text(name)).show_ui(ui, |ui| {
        ui.selectable_value(selected, None, text("None"));
        for effect in soundcraft_dsp::plugins().iter().filter(|effect| !effect.is_instrument && effect.category == category) {
            ui.selectable_value(selected, Some(effect.id), text(effect.name));
        }
    });
}

/// Transient Preferences-window state that is never stored in a session.
#[derive(Debug, Default)]
pub struct PreferencesState {
    search: String,
    draft: Option<PreferencesDraft>,
    popup_open: bool,
    cache_folder: Option<String>,
    cache_error: Option<String>,
}

pub(crate) const MAX_CONTROLLER_PENCIL_MS: u16 = 1000;

const CLIP_GAIN_NUDGE_STEPS: [f64; 7] = [0.1, 0.25, 0.5, 1.0, 2.0, 3.0, 6.0];

impl PreferencesState {
    /// Drops unapplied values and search text when the window is closed by any route.
    pub(crate) fn discard_draft(&mut self) {
        self.draft = None;
        self.search.clear();
        self.popup_open = false;
        self.cache_folder = None;
        self.cache_error = None;
    }
}

/// A declarative preference control, including disabled placeholders without a backend yet.
#[derive(Clone, Copy)]
enum Control {
    Check(&'static str),
    Choice(&'static str, &'static str),
    Value(&'static str, &'static str),
    Button(&'static str),
    Radios(&'static str, &'static [&'static str]),
    Theme,
    ReduceVisualEffects,
    FunctionTooltips,
    DetailedTooltips,
    LauncherAtStartup,
    LauncherAfterClose,
    UndoLevels,
    AutoNameSeparatedClips,
    PreserveFadesWhenEditing,
    SlicedLoopFade,
    EnglishAutomaticNames,
    AutoNameMemoryLocations,
    AutoMarkerColor,
    ClipGainNudge,
    ClipAutoFade,
    VideoAccelerate,
    AudioClipDoubleClick,
    MidiClipDoubleClick,
    ControllerPencilResolution,
    MidiMergeRelease,
    GlobalMidiPlaybackOffset,
    NewTracksTickTimebase,
    NewAudioTracksElastic,
    NewPlaylistsAtTop,
    ShowTargetPlaylistsAfterSend,
    AutoClickTrack,
    ClearRangeOnMusicalEditorOpen,
    HiddenTrackNumbers,
    ConvertImportedWavToBwf,
    EditFollowsClipList,
    SendsDefault,
    SendAssignmentMeter,
    MeterSettings,
    PluginMenuOrganization,
    DefaultEq,
    DefaultDynamics,
    AbsoluteGroupPan,
    DelayTimeMode,
    ZoomHorizontal,
    CollapseZoomRange,
    ZoomTrackView,
    SeparateZoomGrid,
    FollowZoomSelection,
    EditLength,
    PinnedAreaAutoFit,
    PinnedTrackHeight,
    TrackColorRule,
    ClipColorRule,
    WheelScrollSnap,
    FastNavLatch,
    FastNavSpeed,
    OverlapEditing,
    OverlapRecording,
    LoopTakePlaylists,
    PunchCrossfade,
    DpeMinLength,
    RecordInputDelay,
    MidiRecordOffset,
    ReleaseInputOnDisarm,
    AudioTrackRecordLock,
    TransportRecordLock,
    AfterWrite,
    TrimCoalesce,
    IncludeSendsInTrim,
    AutomationMatchTime,
    AllowLatchPrimeInStop,
    EnableAutomationInRecord,
    ConsoleMonitorIndicators,
    SaveLogs,
    ProjectCacheLocation,
    MuteArmedWhileStopped,
    NoiseBurstProtection,
    ThinAutomationAfterPass,
    AutomationThinTolerance,
    AutoArmPluginAutomation,
    BackForwardAmount,
    BackForwardTimeScale,
    EnableCheckpoints,
    CheckpointMinutes,
    SessionBackupRetention,
}

impl Control {
    /// Returns the user-facing name used by the control and search index.
    const fn label(self) -> &'static str {
        match self {
            Self::Check(label) | Self::Button(label) | Self::Choice(label, _) | Self::Value(label, _) | Self::Radios(label, _) => label,
            Self::PluginMenuOrganization => "Organize Plugin Menus By",
            Self::DefaultEq => "Default EQ",
            Self::DefaultDynamics => "Default Dynamics",
            Self::Theme => "UI Theme",
            Self::ReduceVisualEffects => "Reduce Visual Effects",
            Self::FunctionTooltips => "Function Tool Tips",
            Self::DetailedTooltips => "Detailed Tool Tips",
            Self::LauncherAtStartup => "Show Dashboard Window at Startup",
            Self::LauncherAfterClose => "Show Dashboard After Closing a Session",
            Self::UndoLevels => "Levels of Undo",
            Self::AutoNameSeparatedClips => "Auto-Name Separated Clips",
            Self::PreserveFadesWhenEditing => "Preserve Fades when Editing",
            Self::SlicedLoopFade => "Default Sliced-Loop Fade",
            Self::EnglishAutomaticNames => "Default Automatic Naming to English",
            Self::AutoNameMemoryLocations => "Auto-Name Memory Locations when Playing",
            Self::AutoMarkerColor => "Randomize Marker Color Upon Creation",
            Self::ClipAutoFade => "Clip Auto Fade In/Out Length",
            Self::VideoAccelerate => "Enable GPU Processing",
            Self::ClipGainNudge => "Clip Gain Nudge Value",
            Self::AudioClipDoubleClick => "Double-Clicking an Audio Clip Opens",
            Self::MidiClipDoubleClick => "Double-Clicking a MIDI Clip Opens",
            Self::ControllerPencilResolution => "Pencil Resolution for Controller Data",
            Self::MidiMergeRelease => "MIDI Merge Release Mode",
            Self::GlobalMidiPlaybackOffset => "Global MIDI Playback Offset",
            Self::NewTracksTickTimebase => "New Tracks Default to Tick Timebase",
            Self::NewAudioTracksElastic => "Elastic Audio for New Audio Tracks",
            Self::NewPlaylistsAtTop => "Add New Playlists",
            Self::ShowTargetPlaylistsAfterSend => "Show Target Playlists after Sending a Clip Selection",
            Self::AutoClickTrack => "Create a click track in new sessions",
            Self::ClearRangeOnMusicalEditorOpen => "Remove Range Selection after Opening a MIDI or Score Editor",
            Self::ConvertImportedWavToBwf => "Convert Imported WAV Files to Broadcast Wave",
            Self::HiddenTrackNumbers => HIDDEN_TRACK_NUMBERS_LABEL,
            Self::EditFollowsClipList => EDIT_FOLLOWS_CLIP_LIST_LABEL,
            Self::SendsDefault => "Sends Default to",
            Self::SendAssignmentMeter => "Show Send Assignment Level Meter",
            Self::MeterSettings => "Meter Settings",
            Self::AbsoluteGroupPan => "Use Absolute Pan Linking",
            Self::DelayTimeMode => "Time Mode",
            Self::ZoomHorizontal => "Horizontal Zoom",
            Self::CollapseZoomRange => "Remove Range Selection after Zooming In",
            Self::ZoomTrackView => "Track View",
            Self::SeparateZoomGrid => "Separate Grid Settings when Zoomed In",
            Self::FollowZoomSelection => "Zoom Toggle Follows Edit Selection",
            Self::EditLength => "Edit Window Default Length",
            Self::PinnedAreaAutoFit => "Auto-Adjust Pinned Area for Tracks",
            Self::PinnedTrackHeight => "Original Track Height While Pinned",
            Self::TrackColorRule => "Default Track Color Coding",
            Self::ClipColorRule => "Default Clip Color Coding",
            Self::WheelScrollSnap => "Mouse Wheel Scrolling Snaps to Track",
            Self::FastNavLatch => "Latch Fast Forward and Rewind",
            Self::FastNavSpeed => "Custom Fast Forward/Rewind Speed",
            Self::OverlapEditing => "Send Fully Overlapped Clips to a Playlist While Editing",
            Self::OverlapRecording => "Send Fully Overlapped Clips to a Playlist While Recording",
            Self::LoopTakePlaylists => "Create New Playlists when Loop Recording",
            Self::PunchCrossfade => "Punch Recording Crossfade Length",
            Self::DpeMinLength => "Destructive Punch File Length",
            Self::RecordInputDelay => "Record Input Delay",
            Self::MidiRecordOffset => "MIDI Record Offset",
            Self::AudioTrackRecordLock => "Audio Track Record Lock",
            Self::TransportRecordLock => "Transport Record Lock",
            Self::ReleaseInputOnDisarm => "Disable Input Monitoring when Disarming a Stopped Track",
            Self::AfterWrite => "After Write Pass, Switch To",
            Self::TrimCoalesce => "Coalesce Trim Automation",
            Self::IncludeSendsInTrim => "Include Sends in Trim Mode",
            Self::AutomationMatchTime => "Automation Match Time",
            Self::AllowLatchPrimeInStop => "Allow Latch Prime in Stop",
            Self::EnableAutomationInRecord => "Enable Automation in Record",
            Self::ConsoleMonitorIndicators => "Console-Style Input Monitoring Indicators",
            Self::SaveLogs => "Save Logs",
            Self::ProjectCacheLocation => "Change Project Media Cache Location",
            Self::MuteArmedWhileStopped => "Mute Record-Armed Tracks While Stopped",
            Self::NoiseBurstProtection => "Noise Burst Peak Protection",
            Self::ThinAutomationAfterPass => "Thin Automation After Pass",
            Self::AutomationThinTolerance => "Thinning Tolerance",
            Self::AutoArmPluginAutomation => "Arm New Plugin Controls",
            Self::EnableCheckpoints => "Enable Session File Auto Backup",
            Self::CheckpointMinutes => "Backup Every",
            Self::SessionBackupRetention => "Keep Most Recent Session Backups",
            Self::BackForwardAmount => "Back/Forward Amount",
            Self::BackForwardTimeScale => "Back/Forward Time Scale",
        }
    }

    /// Builds the searchable text from a control's label, value and available choices.
    fn search_text(self) -> String {
        let both = bilingual;
        match self {
            Self::Choice(label, value) | Self::Value(label, value) => format!("{} {}", both(label), both(value)),
            Self::Radios(label, values) => format!("{} {}", both(label), values.iter().map(|value| both(value)).collect::<Vec<_>>().join(" ")),
            Self::ReduceVisualEffects => {
                let modes = ReduceVisualEffects::ALL.map(|mode| both(mode.label())).join(" ");
                format!("{} {modes}", both(self.label()))
            }
            Self::PluginMenuOrganization => {
                let modes = PluginMenuOrganization::ALL.map(|mode| both(mode.label())).join(" ");
                format!("{} {modes}", both(self.label()))
            }
            Self::SendsDefault => {
                let levels = SendsDefault::ALL.map(|level| both(level.label())).join(" ");
                format!("{} {levels}", both(self.label()))
            }
            Self::MeterSettings => {
                let kinds = MeterKind::ALL.map(|kind| both(kind.label())).join(" ");
                let holds = HoldMode::ALL.map(|mode| both(mode.label())).join(" ");
                let clears = ClearMode::ALL.map(|mode| both(mode.label())).join(" ");
                format!(
                    "{} Track Meters Master Meters {kinds} {holds} {clears} Decay 0 dB Reference Integration Time Color Break High Color Break Low Peak Hold Clip Indication Calibration Reference Level",
                    both(self.label()),
                )
            }
            Self::DelayTimeMode => format!("{} {} {}", both(self.label()), both("Samples"), both("Milliseconds")),
            Self::ClipGainNudge => {
                let steps = CLIP_GAIN_NUDGE_STEPS.map(|db| format!("{db} dB")).join(" ");
                format!("{} {steps}", both(self.label()))
            }
            Self::AudioClipDoubleClick => {
                let actions = AudioClipDoubleClick::ALL.map(|action| both(action.label())).join(" ");
                format!("{} {actions}", both(self.label()))
            }
            Self::MidiMergeRelease => {
                let modes = MidiMergeRelease::ALL.map(|mode| both(mode.label())).join(" ");
                format!("{} {modes}", both(self.label()))
            }
            Self::MidiClipDoubleClick => format!("{} {} {}", both(self.label()), both("Docked MIDI Editor"), both("Separate MIDI Editor")),
            Self::NewPlaylistsAtTop => format!("{} {} {}", both(self.label()), both("At Top"), both("At Bottom")),
            Self::ZoomHorizontal => format!("{} {} {}", both(self.label()), both("Selection"), both("Last Used")),
            Self::ZoomTrackView => format!("{} {} {}", both(self.label()), both("No Change"), both("Waveforms and Notes")),
            Self::AfterWrite => {
                let modes = AfterWrite::ALL.map(|mode| both(mode.label())).join(" ");
                format!("{} {modes}", both(self.label()))
            }
            Self::TrimCoalesce => {
                let modes = TrimCoalesce::ALL.map(|mode| both(mode.label())).join(" ");
                format!("{} {modes}", both(self.label()))
            }
            Self::BackForwardTimeScale => {
                let units = TRANSPORT_STEP_UNITS.map(|(label, _)| both(label)).join(" ");
                format!("{} {units}", both(self.label()))
            }
            _ => both(self.label()),
        }
    }
}

/// A titled group of controls within a preference page.
#[derive(Clone, Copy)]
struct Section {
    title: &'static str,
    controls: &'static [Control],
}

const DISPLAY: &[Section] = &[
    Section {
        title: "Basics",
        controls: &[
            Control::HiddenTrackNumbers,
            Control::FunctionTooltips,
            Control::DetailedTooltips,
            Control::EditLength,
            Control::PluginMenuOrganization,
            Control::Choice("Organize Track I/O Menus By", "Type"),
            Control::Check("Auto-Switch Input Language"),
            Control::Choice("Language", "English"),
            Control::EnglishAutomaticNames,
            Control::Theme,
            Control::ReduceVisualEffects,
        ],
    },
    Section {
        title: "General Color",
        controls: &[Control::Check("MIDI Note Color Shows Velocity"), Control::TrackColorRule, Control::ClipColorRule],
    },
    Section {
        title: "Warnings & Dialogs",
        controls: &[Control::Button("Reset “Don’t Show This Again” Settings"), Control::LauncherAtStartup, Control::LauncherAfterClose],
    },
    Section {
        title: "Marker Colors",
        controls: &[
            Control::AutoMarkerColor,
            Control::Check("Show Marker Lane Colors in Timeline Rulers"),
            Control::Check("Show Marker Lane Colors in Tracks"),
        ],
    },
    Section {
        title: "Pinned Tracks",
        controls: &[Control::PinnedAreaAutoFit, Control::Check("Adjusting Pinned Area Resizes Tracks"), Control::PinnedTrackHeight],
    },
];

const TRANSPORT_STEP_UNITS: [(&str, TransportStep); 3] =
    [("Seconds", TransportStep::Seconds(1.0)), ("Bars", TransportStep::Bars(2)), ("Quarter notes", TransportStep::QuarterNotes(1))];

const OPERATION: &[Section] = &[
    Section {
        title: "Transport",
        controls: &[
            Control::Check("Timeline Insertion and Play Start Follow Playback"),
            Control::Check("Edit Insertion Follows Scrub and Shuttle"),
            Control::Check("Audio During Fast Forward and Rewind"),
            Control::FastNavLatch,
            Control::Check("Play Start Follows Timeline Selection"),
            Control::Check("Dynamic Transport Follows Selection During Playback"),
            Control::Check("Reserve Voices for Preview in Context"),
            Control::Value("Custom Shuttle Lock Speed", "800 %"),
            Control::FastNavSpeed,
            Control::BackForwardAmount,
            Control::BackForwardTimeScale,
            Control::Radios("Numeric Keypad", &["Classic", "Transport", "Shuttle"]),
            Control::Check("Use Separate Play and Stop Keys"),
        ],
    },
    Section {
        title: "Record",
        controls: &[
            Control::Choice("Record Enable Buttons", "Latch Audio Tracks"),
            Control::EnableAutomationInRecord,
            Control::Check("Link Record and Play Faders"),
            Control::AudioTrackRecordLock,
            Control::TransportRecordLock,
            Control::ReleaseInputOnDisarm,
            Control::MuteArmedWhileStopped,
            Control::Check("Enable DSP Mode for Record-Armed or Input-Monitored Tracks"),
            Control::Check("Disable DSP Mode when Disabling Record and Input"),
            Control::ConsoleMonitorIndicators,
            Control::LoopTakePlaylists,
            Control::Radios("Online Recording Starts", &["At Timecode Lock", "At Insertion or Selection"]),
            Control::DpeMinLength,
        ],
    },
    Section { title: "Auto Backup", controls: &[Control::EnableCheckpoints, Control::SessionBackupRetention, Control::CheckpointMinutes] },
    Section {
        title: "Miscellaneous",
        controls: &[Control::WheelScrollSnap, Control::ClipAutoFade, Control::Value("Local Waveform Cache Versions", "0")],
    },
    Section {
        title: "User Media and Settings Location",
        controls: &[
            Control::Button("Change Documentation and Settings Location"),
            Control::ProjectCacheLocation,
            Control::Button("Change Sound Libraries Location"),
            Control::Check("Show Sound Libraries in Workspace Locations"),
        ],
    },
    Section {
        title: "Video",
        controls: &[
            Control::VideoAccelerate,
            Control::Check("Prevent Tearing"),
            Control::Choice("Play Start Latency", "1 — Shortest"),
            Control::Choice("Slewing", "Disabled While Looping"),
        ],
    },
    Section {
        title: "Data Collection and Personalization",
        controls: &[Control::Check("Anonymous Usage Data"), Control::Check("Personalize the Experience")],
    },
    Section { title: "Logging", controls: &[Control::SaveLogs, Control::Button("Reset Logging"), Control::Check("Advanced Video Logging")] },
];

const EDITING: &[Section] = &[
    Section {
        title: "Clips",
        controls: &[
            Control::Check("Clip List Selection Follows Edit Selection"),
            Control::EditFollowsClipList,
            Control::AutoNameSeparatedClips,
            Control::Check("Separate Clip Operates on All Related Takes"),
            Control::OverlapEditing,
            Control::OverlapRecording,
            Control::Check("Tab Respects Breakpoints in Automation Lanes"),
            Control::Check("Double-Click Selects Automation Breakpoints"),
            Control::ClipGainNudge,
            Control::Choice("Number Keys 1–5 Control", "Zoom Presets"),
            Control::AudioClipDoubleClick,
        ],
    },
    Section {
        title: "Fades",
        controls: &[
            Control::Value("Fades Dialog Preview Pre-Roll", "3000 ms"),
            Control::Value("Fades Dialog Preview Post-Roll", "3000 ms"),
            Control::PunchCrossfade,
            Control::RecordInputDelay,
            Control::PreserveFadesWhenEditing,
            Control::Check("Auto Accept Adjust Bounds"),
            Control::Choice("Smart Tool Fade Adjustment", "Always On"),
            Control::Button("Default Fade In"),
            Control::Button("Default Fade Out"),
            Control::Button("Default Crossfade"),
            Control::SlicedLoopFade,
        ],
    },
    Section {
        title: "Tracks",
        controls: &[
            Control::NewTracksTickTimebase,
            Control::NewAudioTracksElastic,
            Control::Check("Suppress Name Dialog when Creating New Playlists"),
            Control::ShowTargetPlaylistsAfterSend,
            Control::NewPlaylistsAtTop,
        ],
    },
    Section {
        title: "Zoom Toggle",
        controls: &[
            Control::Choice("Vertical MIDI Zoom", "Selection"),
            Control::ZoomHorizontal,
            Control::CollapseZoomRange,
            Control::Choice("Track Height", "Fit to Window"),
            Control::ZoomTrackView,
            Control::SeparateZoomGrid,
            Control::FollowZoomSelection,
        ],
    },
    Section {
        title: "Memory Locations",
        controls: &[
            Control::AutoNameMemoryLocations,
            Control::Check("Recall Memory Location at Original Track"),
            Control::Check("Marker Target Follows First Selected Track"),
        ],
    },
    Section { title: "Undo", controls: &[Control::UndoLevels] },
];

const MIXING: &[Section] = &[
    Section {
        title: "Setup",
        controls: &[
            Control::SendsDefault,
            Control::Check("Send Pans Default to Follow Main Pan"),
            Control::AbsoluteGroupPan,
            Control::Check("Allow Sends to Persist During Low-Latency Monitoring"),
            Control::DefaultEq,
            Control::Choice("Default EQ Insert Slot", "None"),
            Control::DefaultDynamics,
            Control::Choice("Default Dynamics Insert Slot", "None"),
            Control::Check("Auto Insert Default Plugins from Control Surfaces"),
        ],
    },
    Section {
        title: "Controllers",
        controls: &[
            Control::Check("Edit Window Follows Banking"),
            Control::Check("Edit Window Follows Selection"),
            Control::Check("Mix Window Follows Banking"),
            Control::Check("Mix Window Follows Selection"),
            Control::Check("Scroll to Track Banks Controllers"),
            Control::Check("Always Fill Channel Strips when Banking"),
            Control::Check("Always Show Assignable Knob Highlight"),
            Control::Value("Touch Timeout", "1000 ms"),
            Control::Choice("EQ and Dynamics Cycling Starts at Insert", "None"),
        ],
    },
    Section {
        title: "Automation",
        controls: &[
            Control::ThinAutomationAfterPass,
            Control::AutomationThinTolerance,
            Control::AutoArmPluginAutomation,
            Control::Check("Suppress Automation Write-To Warnings"),
            Control::Check("Latch Switch Controls in Touch Mode"),
            Control::AllowLatchPrimeInStop,
            Control::Check("Coalesce when Removing Members from a VCA Group"),
            Control::Check("Standard VCA Logic for Group Attributes"),
            Control::IncludeSendsInTrim,
            Control::Check("Include Control Changes in Undo Queue"),
            Control::Check("Link Object and Audio Recording"),
            Control::AfterWrite,
            Control::TrimCoalesce,
            Control::Value("Steep Breakpoint Smoothing Time", "0 ms"),
            Control::AutomationMatchTime,
            Control::Value("Automation Glide Time", "1000 ms"),
        ],
    },
    Section {
        title: "Delay Compensation",
        controls: &[Control::DelayTimeMode, Control::Check("Compensate Side Chains"), Control::Check("Compensate Hardware Inputs")],
    },
    Section {
        title: "Routing Coefficients",
        controls: &[
            Control::Choice("New Session Fold Down", "Modern"),
            Control::Choice("New Session 5.x to 7.x/9.x", "Direct to Rear Surrounds"),
            Control::Choice("New Session 7.x/9.x to 5.x", "Downmix to Surrounds"),
            Control::Value("New Session Surround to Stereo", "−3.0 dB"),
            Control::Check("New Session Includes LFE in Fold Down"),
            Control::Choice("Current Session Fold Down", "Modern"),
            Control::Choice("Current Session 5.x to 7.x/9.x", "Direct to Rear Surrounds"),
            Control::Choice("Current Session 7.x/9.x to 5.x", "Downmix to Surrounds"),
            Control::Value("Current Session Surround to Stereo", "−3.0 dB"),
            Control::Check("Current Session Includes LFE in Fold Down"),
        ],
    },
];

const METERING: &[Section] = &[
    Section { title: "Track and Master Meter Types, Advanced Settings and Peak / Clip", controls: &[Control::MeterSettings] },
    Section {
        title: "Display",
        controls: &[
            Control::SendAssignmentMeter,
            Control::Check("Show Insert Assignment Gain Reduction Meter"),
            Control::Check("Show Track Gain Reduction Meter"),
            Control::Radios(
                "Gain Reduction Meter Type",
                &["Compressor/Limiter Only", "Expander/Gate Only", "Priority Compressor/Limiter", "Priority Expander/Gate", "All — Summed"],
            ),
        ],
    },
];

const PROCESSING: &[Section] = &[
    Section {
        title: "Offline Processing",
        controls: &[Control::Radios("Default Handle Length", &["Whole File", "Length"]), Control::Value("Handle Length", "2.00 seconds")],
    },
    Section {
        title: "Time Compression / Expansion",
        controls: &[Control::Choice("Processor", "Time Stretch"), Control::Choice("Default Settings", "Factory Default")],
    },
    Section {
        title: "Import",
        controls: &[
            Control::ConvertImportedWavToBwf,
            Control::Check("Automatically Copy Files on Import"),
            Control::Check("Convert Copied Files to Session Format"),
            Control::Check("Do Not Convert Sample Rate on Import"),
            Control::Check("Import Sliced Loops as Clip Groups"),
            Control::Check("Automatically Create Fades"),
            Control::Radios("Desktop Drag-and-Drop Conforms to Session Tempo", &["No Files", "Tagged Loop Files Only", "All Files"]),
            Control::Choice("Sample Rate Conversion Quality", "Highest"),
        ],
    },
    Section {
        title: "Elastic Audio",
        controls: &[
            Control::Choice("Default Plugin", "Polyphonic"),
            Control::Value("Default Input Gain", "0.0 dB"),
            Control::Check("Enable Elastic Audio on New Tracks"),
        ],
    },
    Section { title: "Commit", controls: &[Control::Radios("Rendered File Bit Depth", &["Always Use 32-bit", "Follow Session Settings"])] },
    Section {
        title: "DSP Management",
        controls: &[Control::Check("Open Unresourced DSP Plugins as Native"), Control::Check("Enable Analog Console Processing in New Sessions")],
    },
    Section { title: "ARA", controls: &[Control::Check("Automatic Analysis on Tick-Based Tracks")] },
    Section {
        title: "Miscellaneous",
        controls: &[
            Control::Choice("Parallel Task Optimization", "High"),
            Control::Check("Display Waveforms in Low Resolution While Loading"),
            Control::NoiseBurstProtection,
        ],
    },
];

const MIDI: &[Section] = &[
    Section {
        title: "Basics",
        controls: &[
            Control::ClearRangeOnMusicalEditorOpen,
            Control::Check("Use MIDI to Tap Tempo"),
            Control::Check("Display Events as Modified by Real-Time Properties"),
            Control::Check("Use F11 for Wait for Note"),
            Control::AutoClickTrack,
            Control::Check("MIDI Input Monitoring Follows Selected Track"),
            Control::ControllerPencilResolution,
            Control::GlobalMidiPlaybackOffset,
            Control::MidiRecordOffset,
            Control::MidiClipDoubleClick,
            Control::MidiMergeRelease,
        ],
    },
    Section { title: "Note Display", controls: &[Control::Radios("Middle C", &["C3", "C4", "MIDI Note 60"])] },
    Section {
        title: "Delay Compensation for External Devices",
        controls: &[Control::Check("MIDI Beat Clock"), Control::Check("MIDI Timecode"), Control::Check("MIDI Notes and Controllers")],
    },
    Section { title: "MIDI / Score Editor Display", controls: &[Control::Value("Additional Empty Bars in the Score Editor", "8")] },
];

const COLLABORATION: &[Section] = &[
    Section {
        title: "Track Collaboration",
        controls: &[
            Control::Check("New Tracks Are Shared"),
            Control::Check("First Invite Shares All Tracks"),
            Control::Check("Joining a Project Downloads All Shared Tracks"),
            Control::Check("Enable Track Notes Dialog"),
            Control::Check("Automatically Download New Shared Tracks"),
        ],
    },
    Section {
        title: "Cloud Storage Services",
        controls: &[
            Control::Check("Prevent Others from Overwriting an Open Session"),
            Control::Choice("Lock File Extension", ".lock"),
            Control::Check("Keep Unused Folders on Session Close"),
        ],
    },
];

const SYNCHRONIZATION: &[Section] = &[
    Section {
        title: "Machine Control",
        controls: &[
            Control::Check("Machine Chases Memory Location"),
            Control::Check("Machine Follows Edit Insertion and Scrub"),
            Control::Choice("Controlled Device Type", "Non-Linear Device"),
            Control::Check("Machine Cues Intelligently"),
            Control::Check("Stop at Shuttle Speed Zero"),
            Control::Check("Non-Linear Transport Error Suppression"),
        ],
    },
    Section {
        title: "Remote Mode",
        controls: &[
            Control::Check("Ignore Track Arming"),
            Control::Check("Set Servo Lock at Play"),
            Control::Check("Allow External Track-Arm Commands in Local Mode"),
            Control::Check("Allow External Transport Commands in Local Mode"),
            Control::Value("Punch In Frame Offset", "0 frames"),
            Control::Value("Punch Out Frame Offset", "0 frames"),
            Control::Value("Delay after Play Command", "0 frames"),
        ],
    },
    Section {
        title: "Synchronization",
        controls: &[
            Control::Value("Minimum Sync Delay", "30 frames"),
            Control::Value("Delay before Locking to Longitudinal Timecode", "0 frames"),
            Control::Value("Delay before Locking to Serial Timecode", "0 frames"),
        ],
    },
    Section {
        title: "Linked Systems",
        controls: &[
            Control::Check("Transmit Solos"),
            Control::Check("Receive Solos"),
            Control::Check("Solo Independent of Linked State"),
            Control::Check("Audio Engine Errors Stop All Linked Systems"),
            Control::Check("Transmit Play Selections"),
            Control::Check("Receive Play Selections"),
        ],
    },
];

enum Action {
    Apply,
    Cancel,
}

/// Draws the modal Preferences window and applies or discards its staged values.
pub fn show(app: &mut SoundApp, ctx: &egui::Context) {
    let mut open = app.ui.show_preferences;
    if !open {
        app.preferences.discard_draft();
        return;
    }

    let mut draft = app.preferences.draft.unwrap_or_else(|| PreferencesDraft::from_live(app));
    draft.sync_unedited_from_live(app);
    let draft_before_ui = draft;
    let mut search = std::mem::take(&mut app.preferences.search);
    let agents_shown = agents_page_shown(app);
    let mut page = app.ui.preferences_page;
    // A saved AI Agents page while the window doesn't list it shows the first page.
    if page == PreferencesPage::Agents && !agents_shown {
        page = PreferencesPage::Display;
    }
    let mut action = None;
    select_page_from_keyboard(ctx, &mut page);
    // A single-line text edit releases focus on Enter in the frame that receives the key. Capture
    // ownership before drawing so Enter in Search cannot also apply and close the window.
    let typing = crate::framework::widget_has_keyboard(ctx);
    // egui closes a ComboBox before this window observes Escape, so preserve the previous frame's
    // popup state to keep the same key from also canceling the complete Preferences window.
    let popup_was_open = app.preferences.popup_open;

    // A transparent middle-layer area makes this a modal window without borrowing the app while
    // the window body is drawn. The Preferences window itself is on the foreground layer.
    let screen = ctx.content_rect();
    let window_height = preferences_window_height(screen.height());
    let body_height = (PREFERENCES_BODY_HEIGHT - (PREFERENCES_WINDOW_HEIGHT - window_height)).max(160.0);
    egui::Area::new(egui::Id::unique("preferences_modal_blocker")).order(egui::Order::Middle).fixed_pos(screen.min).show(ctx, |ui| {
        ui.allocate_exact_size(screen.size(), egui::Sense::click_and_drag());
    });

    let mut window = egui::Window::new(crate::localization::text("SoundCraft Preferences"))
        .id(egui::Id::unique("preferences_window"))
        .open(&mut open)
        .order(egui::Order::Foreground)
        .collapsible(false)
        .resizable(false)
        .fixed_size(vec2(PREFERENCES_WINDOW_WIDTH, window_height));
    if let Some([x, y]) = app.ui.preferences_window_pos {
        window = window.default_pos(egui::pos2(x, y));
    }

    let shown = window.show(ctx, |ui| {
        ui.horizontal(|ui| {
            let (icon_rect, _) = ui.allocate_exact_size(vec2(18.0, 18.0), egui::Sense::hover());
            crate::icons::draw(ui.painter(), icon_rect.shrink(1.0), "zoom", Tokens::current().text_dim);
            let search_label = ui.label(crate::localization::text("Search"));
            let edit = egui::TextEdit::singleline(&mut search)
                .id(egui::Id::unique("preferences_search"))
                .hint_text(crate::localization::text("Type to search preferences"))
                .desired_width(f32::INFINITY);
            ui.add(edit).labelled_by(search_label.id);
            if !search.is_empty() && ui.small_button(crate::localization::text("Clear")).clicked() {
                search.clear();
            }
        });
        ui.add_space(4.0);
        tabs(ui, &mut page, &search, agents_shown);
        ui.separator();

        // Reserve the same body height on every page. Only screens shorter than the normal window
        // get an emergency scroll area, keeping the footer reachable without changing tall-screen
        // layout or making the window resizable.
        let body_top = ui.cursor().top();
        if page == PreferencesPage::Agents {
            // The shared page has no scroller of its own: keep the footer reachable on short screens.
            egui::ScrollArea::vertical()
                .id_salt("preferences_agents_body")
                .max_height(body_height)
                .min_scrolled_height(body_height)
                .auto_shrink([false, false])
                .show(ui, |ui| agents_page(app, ui));
        } else {
            let cache_location = app.preferences.cache_folder.as_deref().or(app.ui.shared_project_cache_root.as_deref());
            let cache_error = app.preferences.cache_error.as_deref();
            if window_height < PREFERENCES_WINDOW_HEIGHT {
                egui::ScrollArea::vertical()
                    .id_salt("preferences_body")
                    .max_height(body_height)
                    .min_scrolled_height(body_height)
                    .auto_shrink([false, false])
                    .show(ui, |ui| page_body(ui, page, &search, &mut draft, cache_location, cache_error));
            } else {
                page_body(ui, page, &search, &mut draft, cache_location, cache_error);
            }
        }
        let used_height = ui.cursor().top() - body_top;
        ui.add_space((body_height - used_height).max(0.0));

        ui.separator();
        ui.horizontal(|ui| {
            ui.add_space(ui.available_width() - 176.0);
            if ui.add_sized([80.0, 24.0], egui::Button::new(crate::localization::text("Cancel"))).clicked() {
                action = Some(Action::Cancel);
            }
            if ui.add_sized([80.0, 24.0], egui::Button::new(crate::localization::text("OK")).fill(Tokens::current().accent_dark)).clicked() {
                action = Some(Action::Apply);
            }
        });
    });
    if let Some(shown) = shown {
        let rect = shown.response.rect;
        if rect.min.x.is_finite() && rect.min.y.is_finite() {
            app.ui.preferences_window_pos = Some([rect.min.x, rect.min.y]);
        }
    }
    draft.remember_user_edits(draft_before_ui);
    if std::mem::take(&mut draft.save_logs_requested) {
        let _ = app.run("ui.save_logs", json!({}));
    }
    if std::mem::take(&mut draft.choose_cache_requested) {
        choose_shared_project_cache(app);
    }
    app.preferences.popup_open = ctx.any_popup_open();

    if crate::framework::escape_pressed(ctx) && !popup_was_open {
        action = Some(Action::Cancel);
    } else if action.is_none() && ctx.input(|i| i.key_pressed(Key::Enter)) && !typing {
        action = Some(Action::Apply);
    }

    if !open && action.is_none() {
        action = Some(Action::Cancel);
    }
    if matches!(action, Some(Action::Apply))
        && let Some(path) = app.preferences.cache_folder.clone()
    {
        match validate_shared_project_cache(app, &path) {
            Ok(valid) => {
                app.recent_changed |= app.ui.shared_project_cache_root.as_ref() != Some(&valid);
                app.ui.shared_project_cache_root = Some(valid);
            }
            Err(error) => {
                app.preferences.cache_error = Some(error);
                action = None;
            }
        }
    }
    match action {
        Some(Action::Apply) => {
            let _ = app.run("ui.theme", json!({"mode": draft.theme.id()}));
            let _ = app.run("ui.reduce_visual_effects", json!({"mode": draft.reduce_visual_effects.id()}));
            if app.ui.tooltips != draft.tooltips {
                app.ui.tooltips = draft.tooltips;
                app.recent_changed = true;
            }
            let _ = app.run("ui.undo_levels", json!({"levels": draft.undo_levels}));
            if draft.launcher_at_startup_edited || draft.launcher_after_close_edited {
                let _ = app.run("ui.session_launcher", json!({"startup":draft.launcher_at_startup,"after_close":draft.launcher_after_close}));
            }
            if app.ui.english_automatic_names != draft.english_automatic_names {
                app.ui.english_automatic_names = draft.english_automatic_names;
                app.recent_changed = true;
            }
            let _ = app.run("ui.auto_name_separated_clips", json!({"value": draft.auto_name_separated_clips}));
            app.recent_changed |= app.ui.preserve_fades_when_editing != draft.preserve_fades_when_editing;
            app.ui.preserve_fades_when_editing = draft.preserve_fades_when_editing;
            app.recent_changed |=
                app.ui.sliced_loop_fade_ms != draft.sliced_loop_fade_ms || app.ui.sliced_loop_fade_shape != draft.sliced_loop_fade_shape;
            app.ui.sliced_loop_fade_ms = draft.sliced_loop_fade_ms;
            app.ui.sliced_loop_fade_shape = draft.sliced_loop_fade_shape;
            let _ = app.run("ui.auto_name_memory_locations", json!({"value": draft.auto_name_memory_locations}));
            let _ = app.run(crate::video_track::PROCESSING_COMMAND, json!({"accelerated":draft.video_accelerate}));
            let _ = app.run("ui.auto_marker_color", json!({"value": draft.auto_marker_color}));
            let _ = app.run("ui.clip_gain_nudge", json!({"step_db": draft.clip_gain_nudge_db}));
            let _ = app.run("ui.audio_clip_double_click", json!({"action": draft.audio_clip_double_click}));
            if app.ui.midi_clip_double_click_separate != draft.midi_clip_double_click_separate {
                app.ui.midi_clip_double_click_separate = draft.midi_clip_double_click_separate;
                app.recent_changed = true;
            }
            let _ = app.run("ui.new_tracks_tick_timebase", json!({"value": draft.new_tracks_tick_timebase}));
            let _ = app.run("ui.new_audio_tracks_elastic", json!({"algorithm": draft.new_audio_tracks_elastic}));
            let _ = app.run("ui.new_playlists_at_top", json!({"value": draft.new_playlists_at_top}));
            if app.ui.show_target_playlists_after_send != draft.show_target_playlists_after_send {
                app.ui.show_target_playlists_after_send = draft.show_target_playlists_after_send;
                app.recent_changed = true;
            }
            let _ = app.run("ui.auto_click_track", json!({"value": draft.auto_click_track}));
            if draft.keep_hidden_track_numbers != app.ui.keep_hidden_track_numbers
                || draft.edit_selection_follows_clip_list != app.ui.edit_selection_follows_clip_list
            {
                let _ = app.run(
                    "ui.set",
                    json!({
                        "keep_hidden_track_numbers": draft.keep_hidden_track_numbers,
                        "edit_selection_follows_clip_list": draft.edit_selection_follows_clip_list,
                    }),
                );
            }
            if app.ui.convert_imported_wav_to_bwf != draft.convert_imported_wav_to_bwf {
                app.ui.convert_imported_wav_to_bwf = draft.convert_imported_wav_to_bwf;
                app.recent_changed = true;
            }
            let _ = app.run("ui.sends_default", json!({"level": draft.sends_default.id()}));
            let _ = app.run("ui.zoom_toggle_settings", json!(draft.zoom_toggle));
            let _ = app.run(
                "ui.set",
                json!({
                    "plugin_menu_organization": draft.plugin_menu_organization,
                    "default_eq": draft.default_eq,
                    "default_dynamics": draft.default_dynamics,
                    "after_write": draft.after_write,
                    "trim_coalesce": draft.trim_coalesce,
                    "include_sends_in_trim": draft.include_sends_in_trim,
                    "show_send_assignment_meter": draft.show_send_assignment_meter,
                    "absolute_group_pan": draft.absolute_group_pan,
                    "delay_time_mode": draft.delay_time_mode,
                    "clear_range_on_musical_editor_open": draft.clear_range_on_musical_editor_open,
                    "midi_controller_pencil_ms": draft.midi_controller_pencil_ms,
                    "automation_match_ms": draft.automation_match_ms,
                    "edit_length_seconds": draft.edit_length_seconds,
                    "pinned_area_auto_fit": draft.pinned_area_auto_fit,
                    "release_input_on_disarm": draft.release_input_on_disarm,
                    "allow_latch_prime_in_stop": draft.allow_latch_prime_in_stop,
                    "enable_automation_in_record": draft.enable_automation_in_record,
                    "console_monitor_indicators": draft.console_monitor_indicators,
                    "mute_armed_while_stopped": draft.mute_armed_while_stopped,
                    "noise_burst_protection": draft.noise_burst_protection,
                    "thin_automation_after_pass": draft.thin_automation_after_pass,
                "auto_arm_plugin_automation": draft.auto_arm_plugin_automation,
                    "automation_thin_tolerance": draft.automation_thin_tolerance,
                }),
            );
            if draft.overlap_editing_edited || draft.overlap_recording_edited {
                let _ = app.run("mix.overlap_to_playlist", json!({"editing": draft.overlap_editing, "recording": draft.overlap_recording}));
            }
            if draft.loop_take_playlists_edited {
                let _ = app.run("mix.loop_takes_new_playlists", json!({"value": draft.loop_take_playlists}));
            }
            if draft.punch_crossfade_edited {
                let _ = app.run("setup.punch_crossfade", json!({"length": {"seconds": draft.punch_crossfade_ms / 1000.0}}));
            }
            if draft.dpe_min_length_edited {
                let _ = app.run("setup.dpe_min_length", json!({"length": {"minutes": draft.dpe_min_length_minutes}}));
            }
            if draft.record_input_delay_edited {
                let _ = app.run("setup.record_input_delay", json!({"samples": draft.record_input_delay}));
            }
            if draft.midi_record_offset_edited {
                let _ = app.run("setup.midi_record_offset", json!({"samples": draft.midi_record_offset}));
            }
            if draft.pinned_track_height_edited
                || draft.track_color_rule_edited
                || draft.clip_color_rule_edited
                || draft.wheel_scroll_snap_edited
                || draft.fast_nav_latch_edited
                || draft.fast_nav_speed_edited
            {
                let _ = app.run(
                    "view.layout_options",
                    json!({
                        "pinned_height": draft.pinned_track_height.to_lowercase(),
                        "track_color_rule": if draft.track_color_rule == "Track Type" { "type" } else { "order" },
                        "clip_color_rule": if draft.clip_color_rule == "Source" { "source" } else { "track" },
                        "wheel_snap": draft.wheel_scroll_snap,
                        "fast_nav_latch": draft.fast_nav_latch,
                        "fast_nav_speed": draft.fast_nav_speed,
                    }),
                );
            }
            if draft.meter_edited {
                let m = draft.meter;
                let _ = app.run(
                    "setup.meter",
                    json!({
                        "action": "set",
                        "linked": m.linked,
                        "track_kind": m.track_kind.id(),
                        "master_kind": m.master_kind.id(),
                        "release_db_per_second": m.release_db_per_second,
                        "integration_ms": m.integration_ms,
                        "reference_dbfs": m.reference_dbfs,
                        "color_high_db": m.color_high_db,
                        "color_low_db": m.color_low_db,
                        "peak_hold": m.peak_hold.id(),
                        "clip_clear": m.clip_clear.id(),
                    }),
                );
            }
            if draft.checkpoints_edited {
                let _ = app.run(
                    "ui.session_checkpoints",
                    json!({"enabled": draft.checkpoints.enabled, "minutes": draft.checkpoints.minutes, "keep_backups": draft.checkpoints.keep_backups}),
                );
            }
            if draft.transport_step_edited {
                let params = match draft.transport_step {
                    TransportStep::Seconds(seconds) => json!({"seconds": seconds}),
                    TransportStep::Bars(bars) => json!({"bars": bars}),
                    TransportStep::QuarterNotes(notes) => json!({"quarter_notes": notes}),
                };
                let _ = app.run("transport.step", params);
            }
            if draft.clip_auto_fade_edited {
                let _ = app.run("setup.clip_auto_fade", json!({"ms": draft.clip_auto_fade_ms}));
            }
            if draft.global_midi_playback_offset_edited {
                let _ = app.run("setup.midi_playback_offset", json!({"samples": draft.global_midi_playback_offset}));
            }
            if draft.record_locks_edited {
                let _ = app
                    .run("options.record_locks", json!({"audio_tracks": draft.record_locks.audio_tracks, "transport": draft.record_locks.transport}));
            }
            if draft.midi_merge_release_edited {
                let _ = app.run("options.midi_merge_release", json!({"mode": draft.midi_merge_release.id()}));
            }
            open = false;
            app.preferences.discard_draft();
        }
        Some(Action::Cancel) => {
            open = false;
            app.preferences.discard_draft();
        }
        None => {
            app.preferences.draft = Some(draft);
            app.preferences.search = search;
        }
    }
    app.ui.preferences_page = page;
    app.ui.show_preferences = open;
}

/// Caps the normal fixed window height so its frame and footer remain inside short screens.
fn preferences_window_height(screen_height: f32) -> f32 {
    (screen_height - PREFERENCES_SCREEN_MARGIN).clamp(PREFERENCES_MIN_HEIGHT, PREFERENCES_WINDOW_HEIGHT)
}

/// Whether Preferences lists the AI Agents page: this window takes agents and the suite's `AI-MCP`
/// flag is on.
#[cfg(not(target_arch = "wasm32"))]
fn agents_page_shown(app: &SoundApp) -> bool {
    app.agents().is_some_and(crate::agents::Agents::mcp_flag)
}

#[cfg(target_arch = "wasm32")]
fn agents_page_shown(_: &SoundApp) -> bool {
    false
}

/// The AI Agents page over the saved agent settings. A change runs `ui.agent_settings`, which saves
/// it where `soundcraft-cli mcp` reads it, at once: OK and Cancel don't apply to it, and the page
/// says so.
#[cfg(not(target_arch = "wasm32"))]
fn agents_page(app: &mut SoundApp, ui: &mut egui::Ui) {
    use craft_automation::agents::AgentSettings;
    use craft_automation::ui::agents::AgentsPage;
    use craft_ui::patterns::preferences::SettingsDraft;
    const KEY: &str = "agents";
    let Some(agents) = app.agents() else { return };
    let (settings, status) = (agents.settings().clone(), agents.status().clone());
    ui.label(
        RichText::new(crate::localization::text("These settings are saved as you change them; Cancel doesn't undo them."))
            .color(Tokens::current().text_dim),
    );
    ui.add_space(4.0);
    let mut draft = SettingsDraft::default();
    if draft.replace(&json!({ KEY: &settings })).is_err() {
        return;
    }
    let out = AgentsPage::new(KEY, &mut draft, &status).mcp_flag(true).show(ui);
    if out.browsing.is_some() {
        // SoundCraft gives the shared page no file service: say so rather than do nothing.
        app.ui.status = crate::localization::text("Browse… isn't available on this page yet: type the folder's path.").to_owned();
    }
    if !out.changed {
        return;
    }
    let Some(next) = draft.get::<AgentSettings>(KEY).filter(|next| *next != settings) else { return };
    let params =
        json!({"controlPort": next.control_port, "readRoot": next.read_root, "writeRoot": next.write_root, "whenAppClosed": next.when_app_closed});
    if let Err(e) = app.run(crate::agents::SETTINGS_COMMAND, params) {
        app.ui.status = e;
    }
}

#[cfg(target_arch = "wasm32")]
fn agents_page(_: &mut SoundApp, _: &mut egui::Ui) {}

/// Draws the fixed-order page tabs and highlights pages containing a search match; the AI Agents
/// page follows them when `agents` is set.
fn tabs(ui: &mut egui::Ui, page: &mut PreferencesPage, search: &str, agents: bool) {
    let t = Tokens::current();
    egui::ScrollArea::horizontal().id_salt("preferences_tabs").show(ui, |ui| {
        ui.horizontal(|ui| {
            for candidate in PreferencesPage::ALL.into_iter().chain(agents.then_some(PreferencesPage::Agents)) {
                let hit = page_matches(candidate, search);
                let text = if !search.is_empty() && hit {
                    RichText::new(crate::localization::text(candidate.label())).color(t.meter_yellow)
                } else {
                    RichText::new(crate::localization::text(candidate.label()))
                };
                if ui.selectable_label(*page == candidate, text).clicked() {
                    *page = candidate;
                }
            }
        });
    });
}

fn validate_shared_project_cache(app: &mut SoundApp, path: &str) -> Result<String, String> {
    let result = app.run("shared_project.validate_cache_root", json!({"cache_root": path}))?;
    result["cache_root"].as_str().map(str::to_owned).ok_or_else(|| crate::localization::text("The cache folder is unavailable.").into())
}

fn choose_shared_project_cache(app: &mut SoundApp) {
    let Some(pick) = &app.services.pick_folder else { return };
    let path = app.preferences.cache_folder.as_deref().or(app.ui.shared_project_cache_root.as_deref()).unwrap_or(".");
    let Some(chosen) = pick(std::path::Path::new(path)) else { return };
    let result = crate::dialogs::unicode(&chosen).map_err(|error| error.to_string()).and_then(|path| validate_shared_project_cache(app, path));
    match result {
        Ok(path) => {
            app.preferences.cache_folder = Some(path);
            app.preferences.cache_error = None;
        }
        Err(error) => app.preferences.cache_error = Some(error),
    }
}

/// Draws one page using its standard two-column section layout.
fn page_body(
    ui: &mut egui::Ui,
    page: PreferencesPage,
    search: &str,
    draft: &mut PreferencesDraft,
    cache_location: Option<&str>,
    cache_error: Option<&str>,
) {
    if page == PreferencesPage::Mixing {
        mixing_page_body(ui, search, draft);
        return;
    }

    let sections = page.sections();
    ui.columns(2, |columns| {
        for (index, section) in sections.iter().enumerate() {
            let column = index % 2;
            let ui = &mut columns[column];
            section_ui(ui, page, *section, search, draft);
            if section.controls.iter().any(|control| matches!(control, Control::ProjectCacheLocation)) {
                if let Some(path) = cache_location {
                    ui.add(egui::Label::new(path).truncate()).on_hover_text(path);
                }
                if let Some(error) = cache_error {
                    let message = crate::localized_format!("Cache location unavailable: {error}", error = crate::localization::error_text(error));
                    let response = ui.label(message);
                    ui.ctx().accesskit_node_builder(response.id, |node| node.set_live(egui::accesskit::Live::Polite));
                }
            }
            ui.add_space(6.0);
        }
    });
}

/// Draws the Mixing page whose larger sections use explicit column splits.
fn mixing_page_body(ui: &mut egui::Ui, search: &str, draft: &mut PreferencesDraft) {
    ui.columns(2, |columns| {
        section_ui(&mut columns[0], PreferencesPage::Mixing, MIXING[0], search, draft);
        section_ui(&mut columns[1], PreferencesPage::Mixing, MIXING[1], search, draft);
    });
    ui.add_space(6.0);
    section_ui_columns(ui, PreferencesPage::Mixing, MIXING[2], 11, search, draft);
    ui.add_space(6.0);
    section_ui_columns(ui, PreferencesPage::Mixing, MIXING[3], 1, search, draft);
    ui.add_space(6.0);
    section_ui_columns(ui, PreferencesPage::Mixing, MIXING[4], 5, search, draft);
}

/// Draws every control in one section inside its shared frame.
fn section_ui(ui: &mut egui::Ui, page: PreferencesPage, section: Section, search: &str, draft: &mut PreferencesDraft) {
    section_frame(ui, section, search, |ui| {
        for (index, control) in section.controls.iter().copied().enumerate() {
            control_ui(ui, page, section.title, index, control, search, draft);
        }
    });
}

/// Draws a section's title and border, including search-match highlighting.
fn section_frame(ui: &mut egui::Ui, section: Section, search: &str, add_contents: impl FnOnce(&mut egui::Ui)) {
    let t = Tokens::current();
    let section_hit = text_matches(&bilingual(section.title), search);
    let stroke = if !search.is_empty() && section_hit { Stroke::new(1.5, t.meter_yellow) } else { Stroke::new(1.0, t.border) };
    egui::Frame::new().fill(t.panel_bg2).stroke(stroke).corner_radius(3.0).inner_margin(egui::Margin::same(6)).show(ui, |ui| {
        ui.set_min_width((ui.available_width() - 12.0).max(280.0));
        egui::Frame::new().fill(t.toolbar_group).inner_margin(egui::Margin::symmetric(6, 3)).show(ui, |ui| {
            let title = if !search.is_empty() && section_hit {
                RichText::new(crate::localization::text(section.title)).strong().color(t.meter_yellow)
            } else {
                RichText::new(crate::localization::text(section.title)).strong()
            };
            ui.label(title);
        });
        ui.add_space(3.0);
        add_contents(ui);
    });
}

/// Draws one long section in two columns at a stable catalog index.
fn section_ui_columns(ui: &mut egui::Ui, page: PreferencesPage, section: Section, split_at: usize, search: &str, draft: &mut PreferencesDraft) {
    section_frame(ui, section, search, |ui| {
        let split_at = split_at.min(section.controls.len());
        ui.columns(2, |columns| {
            for (index, control) in section.controls[..split_at].iter().copied().enumerate() {
                control_ui(&mut columns[0], page, section.title, index, control, search, draft);
            }
            for (offset, control) in section.controls[split_at..].iter().copied().enumerate() {
                control_ui(&mut columns[1], page, section.title, split_at + offset, control, search, draft);
            }
        });
    });
}

/// Draws an implemented control or a disabled placeholder for unavailable behavior.
/// The meter profile controls: linked track/master types, ballistics, calibration, colour breaks,
/// peak/clip modes and the advanced-settings reset. Everything edits the open draft; Apply sends
/// one `setup.meter` command.
fn meter_settings_ui(
    ui: &mut egui::Ui,
    page: PreferencesPage,
    section: &str,
    index: usize,
    draft: &mut PreferencesDraft,
    label: &dyn Fn(&'static str) -> RichText,
) {
    let mut cfg = draft.meter;
    ui.checkbox(&mut cfg.linked, label("Track and Master Meter Types Linked"));
    ui.horizontal(|ui| {
        ui.label(label("Meter Type"));
        egui::ComboBox::new(("preference", page, section, index, "track_meter"), label("Track Meters"))
            .selected_text(crate::localization::text(cfg.track_kind.label()))
            .show_ui(ui, |ui| {
                for kind in MeterKind::ALL {
                    ui.selectable_value(&mut cfg.track_kind, kind, crate::localization::text(kind.label()));
                }
            });
        ui.add_enabled_ui(!cfg.linked, |ui| {
            egui::ComboBox::new(("preference", page, section, index, "master_meter"), label("Master Meters"))
                .selected_text(crate::localization::text(cfg.master_kind.label()))
                .show_ui(ui, |ui| {
                    for kind in MeterKind::ALL {
                        ui.selectable_value(&mut cfg.master_kind, kind, crate::localization::text(kind.label()));
                    }
                });
        });
    });
    if cfg.linked {
        cfg.master_kind = cfg.track_kind;
    }
    ui.separator();
    ui.horizontal(|ui| {
        let field = ui.label(label("Decay"));
        ui.add(
            egui::DragValue::new(&mut cfg.release_db_per_second)
                .range(MeterConfig::RELEASE_RANGE.0..=MeterConfig::RELEASE_RANGE.1)
                .suffix(" dB/s")
                .speed(0.5),
        )
        .labelled_by(field.id);
    });
    ui.horizontal(|ui| {
        let field = ui.label(label("Integration Time"));
        ui.add(
            egui::DragValue::new(&mut cfg.integration_ms)
                .range(MeterConfig::INTEGRATION_RANGE.0..=MeterConfig::INTEGRATION_RANGE.1)
                .suffix(" ms")
                .speed(5.0),
        )
        .labelled_by(field.id);
    });
    ui.horizontal(|ui| {
        let field = ui.label(label("Color Break High"));
        ui.add(egui::DragValue::new(&mut cfg.color_high_db).range(MeterConfig::COLOR_RANGE.0..=MeterConfig::COLOR_RANGE.1).suffix(" dB").speed(0.5))
            .labelled_by(field.id);
    });
    ui.horizontal(|ui| {
        let field = ui.label(label("Color Break Low"));
        ui.add(egui::DragValue::new(&mut cfg.color_low_db).range(MeterConfig::COLOR_RANGE.0..=MeterConfig::COLOR_RANGE.1).suffix(" dB").speed(0.5))
            .labelled_by(field.id);
    });
    if cfg.color_low_db >= cfg.color_high_db {
        cfg.color_low_db = cfg.color_high_db - 1.0;
    }
    if ui.button(label("Reset Advanced Meter Settings")).clicked() {
        let defaults = MeterConfig::default();
        cfg.release_db_per_second = defaults.release_db_per_second;
        cfg.integration_ms = defaults.integration_ms;
        cfg.reference_dbfs = defaults.reference_dbfs;
        cfg.color_high_db = defaults.color_high_db;
        cfg.color_low_db = defaults.color_low_db;
        cfg.peak_hold = defaults.peak_hold;
        cfg.clip_clear = defaults.clip_clear;
    }
    ui.separator();
    egui::ComboBox::new(("preference", page, section, index, "peak_hold"), label("Peak Hold"))
        .selected_text(crate::localization::text(cfg.peak_hold.label()))
        .show_ui(ui, |ui| {
            for mode in HoldMode::ALL {
                ui.selectable_value(&mut cfg.peak_hold, mode, crate::localization::text(mode.label()));
            }
        });
    egui::ComboBox::new(("preference", page, section, index, "clip_clear"), label("Clip Indication"))
        .selected_text(crate::localization::text(cfg.clip_clear.label()))
        .show_ui(ui, |ui| {
            for mode in ClearMode::ALL {
                ui.selectable_value(&mut cfg.clip_clear, mode, crate::localization::text(mode.label()));
            }
        });
    ui.horizontal(|ui| {
        let field = ui.label(label("Calibration Reference Level"));
        ui.add(
            egui::DragValue::new(&mut cfg.reference_dbfs)
                .range(MeterConfig::REFERENCE_RANGE.0..=MeterConfig::REFERENCE_RANGE.1)
                .suffix(" dB")
                .speed(0.5),
        )
        .labelled_by(field.id);
    });
    if cfg != draft.meter {
        draft.meter = cfg;
        draft.meter_edited = true;
    }
}

fn control_ui(ui: &mut egui::Ui, page: PreferencesPage, section: &str, index: usize, control: Control, search: &str, draft: &mut PreferencesDraft) {
    let t = Tokens::current();
    let hit = text_matches(&control.search_text(), search);
    let label = |text: &'static str| {
        let text = crate::localization::text(text);
        if !search.is_empty() && hit { RichText::new(text).color(t.meter_yellow) } else { RichText::new(text) }
    };
    let id = ("preference", page, section, index);
    match control {
        Control::Theme => {
            egui::ComboBox::new(id, label("UI Theme")).selected_text(crate::localization::text(draft.theme.label())).show_ui(ui, |ui| {
                for mode in ThemeMode::ALL {
                    ui.selectable_value(&mut draft.theme, mode, crate::localization::text(mode.label()));
                }
            });
        }
        Control::ReduceVisualEffects => {
            egui::ComboBox::new(id, label("Reduce Visual Effects"))
                .selected_text(crate::localization::text(draft.reduce_visual_effects.label()))
                .show_ui(ui, |ui| {
                    for mode in ReduceVisualEffects::ALL {
                        ui.selectable_value(&mut draft.reduce_visual_effects, mode, crate::localization::text(mode.label()));
                    }
                });
        }
        Control::FunctionTooltips => {
            ui.checkbox(&mut draft.tooltips.functions, label(control.label()));
        }
        Control::DetailedTooltips => {
            ui.checkbox(&mut draft.tooltips.details, label(control.label()));
        }
        Control::LauncherAtStartup => {
            ui.checkbox(&mut draft.launcher_at_startup, label(control.label()));
        }
        Control::LauncherAfterClose => {
            ui.checkbox(&mut draft.launcher_after_close, label(control.label()));
        }
        Control::UndoLevels => {
            ui.horizontal(|ui| {
                ui.label(label("Levels of Undo"));
                ui.add(egui::DragValue::new(&mut draft.undo_levels).range(1..=64));
            });
        }
        Control::EnglishAutomaticNames => {
            ui.checkbox(&mut draft.english_automatic_names, label(control.label()));
        }
        Control::AutoNameSeparatedClips => {
            ui.checkbox(&mut draft.auto_name_separated_clips, label(control.label()));
        }
        Control::SlicedLoopFade => {
            ui.horizontal(|ui| {
                let length = ui.label(label(control.label()));
                ui.add(
                    egui::DragValue::new(&mut draft.sliced_loop_fade_ms)
                        .range(0.0..=soundcraft_engine::cmd::SLICED_LOOP_MAX_FADE_MS)
                        .suffix(label(" ms"))
                        .max_decimals(2),
                )
                .labelled_by(length.id);
                egui::ComboBox::new(id, label("Slice fade shape")).selected_text(label(draft.sliced_loop_fade_shape.label())).show_ui(ui, |ui| {
                    for shape in FadeShape::ALL {
                        ui.selectable_value(&mut draft.sliced_loop_fade_shape, shape, label(shape.label()));
                    }
                });
            });
        }
        Control::PreserveFadesWhenEditing => {
            ui.checkbox(&mut draft.preserve_fades_when_editing, label(control.label()));
        }
        Control::AutoNameMemoryLocations => {
            ui.checkbox(&mut draft.auto_name_memory_locations, label(control.label()));
        }
        Control::AutoMarkerColor => {
            ui.checkbox(&mut draft.auto_marker_color, label(control.label()));
        }
        Control::VideoAccelerate => {
            ui.checkbox(&mut draft.video_accelerate, label(control.label()));
        }
        Control::ClipAutoFade => {
            ui.horizontal(|ui| {
                let field = ui.label(label(control.label()));
                ui.add(
                    egui::DragValue::new(&mut draft.clip_auto_fade_ms)
                        .range(0.0..=soundcraft_mix::MAX_AUTO_CLIP_FADE_MS)
                        .suffix(label(" ms"))
                        .max_decimals(2),
                )
                .labelled_by(field.id);
            });
        }
        Control::ClipGainNudge => {
            egui::ComboBox::new(id, label(control.label())).selected_text(format!("{} dB", draft.clip_gain_nudge_db)).show_ui(ui, |ui| {
                for db in CLIP_GAIN_NUDGE_STEPS {
                    ui.selectable_value(&mut draft.clip_gain_nudge_db, db, format!("{db} dB"));
                }
            });
        }
        Control::AudioClipDoubleClick => {
            egui::ComboBox::new(id, label(control.label())).selected_text(label(draft.audio_clip_double_click.label())).show_ui(ui, |ui| {
                for action in AudioClipDoubleClick::ALL {
                    ui.selectable_value(&mut draft.audio_clip_double_click, action, label(action.label()));
                }
            });
        }
        Control::MidiClipDoubleClick => {
            let current = if draft.midi_clip_double_click_separate { "Separate MIDI Editor" } else { "Docked MIDI Editor" };
            egui::ComboBox::new(id, label(control.label())).selected_text(label(current)).show_ui(ui, |ui| {
                ui.selectable_value(&mut draft.midi_clip_double_click_separate, false, label("Docked MIDI Editor"));
                ui.selectable_value(&mut draft.midi_clip_double_click_separate, true, label("Separate MIDI Editor"));
            });
        }
        Control::ControllerPencilResolution => {
            let title = ui.label(label(control.label()));
            ui.add(egui::DragValue::new(&mut draft.midi_controller_pencil_ms).range(1..=MAX_CONTROLLER_PENCIL_MS).suffix(" ms"))
                .labelled_by(title.id);
        }
        Control::GlobalMidiPlaybackOffset => {
            let title = ui.label(label(control.label()));
            let limit = soundcraft_mix::MIDI_GLOBAL_PLAYBACK_OFFSET_LIMIT;
            ui.add(
                egui::DragValue::new(&mut draft.global_midi_playback_offset)
                    .range(-limit..=limit)
                    .suffix(format!(" {}", crate::localization::text("samples"))),
            )
            .labelled_by(title.id);
        }
        Control::MidiMergeRelease => {
            egui::ComboBox::new(id, label(control.label())).selected_text(label(draft.midi_merge_release.label())).show_ui(ui, |ui| {
                for mode in MidiMergeRelease::ALL {
                    ui.selectable_value(&mut draft.midi_merge_release, mode, label(mode.label()));
                }
            });
        }
        Control::NewTracksTickTimebase => {
            ui.checkbox(&mut draft.new_tracks_tick_timebase, label(control.label()));
        }
        Control::NewAudioTracksElastic => {
            use soundcraft_engine::feature_names::{ELASTIC_ALGORITHMS, elastic_label};
            egui::ComboBox::new(id, label(control.label())).selected_text(label(elastic_label(draft.new_audio_tracks_elastic))).show_ui(ui, |ui| {
                for algorithm in ELASTIC_ALGORITHMS {
                    ui.selectable_value(&mut draft.new_audio_tracks_elastic, algorithm, label(elastic_label(algorithm)));
                }
            });
        }
        Control::NewPlaylistsAtTop => {
            let current = if draft.new_playlists_at_top { "At Top" } else { "At Bottom" };
            egui::ComboBox::new(id, label(control.label())).selected_text(label(current)).show_ui(ui, |ui| {
                ui.selectable_value(&mut draft.new_playlists_at_top, true, label("At Top"));
                ui.selectable_value(&mut draft.new_playlists_at_top, false, label("At Bottom"));
            });
        }
        Control::ShowTargetPlaylistsAfterSend => {
            ui.checkbox(&mut draft.show_target_playlists_after_send, label(control.label()));
        }
        Control::AutoClickTrack => {
            ui.checkbox(&mut draft.auto_click_track, label(control.label()));
        }
        Control::ClearRangeOnMusicalEditorOpen => {
            ui.checkbox(&mut draft.clear_range_on_musical_editor_open, label(control.label()));
        }
        Control::AbsoluteGroupPan => {
            ui.checkbox(&mut draft.absolute_group_pan, label(control.label()));
        }
        Control::DelayTimeMode => {
            egui::ComboBox::new(id, label(control.label())).selected_text(label(draft.delay_time_mode.label())).show_ui(ui, |ui| {
                for mode in DelayTimeMode::ALL {
                    ui.selectable_value(&mut draft.delay_time_mode, mode, label(mode.label()));
                }
            });
        }
        Control::PluginMenuOrganization => {
            egui::ComboBox::new(id, label(control.label())).selected_text(label(draft.plugin_menu_organization.label())).show_ui(ui, |ui| {
                for mode in PluginMenuOrganization::ALL {
                    ui.selectable_value(&mut draft.plugin_menu_organization, mode, label(mode.label()));
                }
            });
        }
        Control::DefaultEq => effect_choice(ui, egui::Id::unique(id), control.label(), soundcraft_dsp::Category::Eq, &mut draft.default_eq),
        Control::DefaultDynamics => {
            effect_choice(ui, egui::Id::unique(id), control.label(), soundcraft_dsp::Category::Dynamics, &mut draft.default_dynamics);
        }
        Control::MeterSettings => meter_settings_ui(ui, page, section, index, draft, &label),
        Control::SendAssignmentMeter => {
            ui.checkbox(&mut draft.show_send_assignment_meter, label(control.label()));
        }
        Control::SendsDefault => {
            egui::ComboBox::new(id, label("Sends Default to")).selected_text(crate::localization::text(draft.sends_default.label())).show_ui(
                ui,
                |ui| {
                    for level in SendsDefault::ALL {
                        ui.selectable_value(&mut draft.sends_default, level, crate::localization::text(level.label()));
                    }
                },
            );
        }
        Control::ZoomHorizontal => {
            let current = if draft.zoom_toggle.last_scale { "Last Used" } else { "Selection" };
            egui::ComboBox::new(id, label("Horizontal Zoom")).selected_text(label(current)).show_ui(ui, |ui| {
                ui.selectable_value(&mut draft.zoom_toggle.last_scale, false, label("Selection"));
                ui.selectable_value(&mut draft.zoom_toggle.last_scale, true, label("Last Used"));
            });
        }
        Control::CollapseZoomRange => {
            ui.checkbox(&mut draft.zoom_toggle.collapse_range, label("Remove Range Selection after Zooming In"));
        }
        Control::ZoomTrackView => {
            let value = &mut draft.zoom_toggle.waveforms_and_notes;
            let current = if *value { "Waveforms and Notes" } else { "No Change" };
            egui::ComboBox::new(id, label(control.label())).selected_text(label(current)).show_ui(ui, |ui| {
                ui.selectable_value(value, false, label("No Change"));
                ui.selectable_value(value, true, label("Waveforms and Notes"));
            });
        }
        Control::SeparateZoomGrid => {
            ui.checkbox(&mut draft.zoom_toggle.separate_grid, label(control.label()));
        }
        Control::FollowZoomSelection => {
            ui.checkbox(&mut draft.zoom_toggle.follow_selection, label(control.label()));
        }
        Control::PinnedAreaAutoFit => {
            ui.checkbox(&mut draft.pinned_area_auto_fit, label("Auto-Adjust Pinned Area for Tracks"));
        }
        Control::PinnedTrackHeight => {
            egui::ComboBox::new(id, label(control.label())).selected_text(label(draft.pinned_track_height)).show_ui(ui, |ui| {
                for height in ["Original", "Micro", "Mini", "Small", "Medium", "Large", "Jumbo", "Extreme"] {
                    ui.selectable_value(&mut draft.pinned_track_height, height, label(height));
                }
            });
        }
        Control::TrackColorRule => {
            egui::ComboBox::new(id, label(control.label())).selected_text(label(draft.track_color_rule)).show_ui(ui, |ui| {
                for rule in ["Track Order", "Track Type"] {
                    ui.selectable_value(&mut draft.track_color_rule, rule, label(rule));
                }
            });
        }
        Control::ClipColorRule => {
            egui::ComboBox::new(id, label(control.label())).selected_text(label(draft.clip_color_rule)).show_ui(ui, |ui| {
                for rule in ["Track Color", "Source"] {
                    ui.selectable_value(&mut draft.clip_color_rule, rule, label(rule));
                }
            });
        }
        Control::WheelScrollSnap => {
            ui.checkbox(&mut draft.wheel_scroll_snap, label(control.label()));
        }
        Control::FastNavLatch => {
            ui.checkbox(&mut draft.fast_nav_latch, label(control.label()));
        }
        Control::FastNavSpeed => {
            ui.horizontal(|ui| {
                let caption = ui.label(label(control.label()));
                ui.add(egui::DragValue::new(&mut draft.fast_nav_speed).range(100.0..=800.0).suffix(" %")).labelled_by(caption.id);
            });
        }
        Control::EditLength => {
            ui.horizontal(|ui| {
                let caption = ui.label(label("Edit Window Default Length"));
                ui.add(egui::DragValue::new(&mut draft.edit_length_seconds).range(1..=86_400).suffix(" s")).labelled_by(caption.id);
            });
        }
        Control::AudioTrackRecordLock => {
            ui.checkbox(&mut draft.record_locks.audio_tracks, label(control.label()));
        }
        Control::TransportRecordLock => {
            ui.checkbox(&mut draft.record_locks.transport, label(control.label()));
        }
        Control::OverlapEditing => {
            if ui.checkbox(&mut draft.overlap_editing, label(control.label())).changed() {
                draft.overlap_editing_edited = true;
            }
        }
        Control::OverlapRecording => {
            if ui.checkbox(&mut draft.overlap_recording, label(control.label())).changed() {
                draft.overlap_recording_edited = true;
            }
        }
        Control::LoopTakePlaylists => {
            if ui.checkbox(&mut draft.loop_take_playlists, label(control.label())).changed() {
                draft.loop_take_playlists_edited = true;
            }
        }
        Control::PunchCrossfade => {
            ui.horizontal(|ui| {
                ui.label(label(control.label()));
                let field = ui.add(egui::DragValue::new(&mut draft.punch_crossfade_ms).range(0.0..=5_000.0).suffix(" ms"));
                field.clone().accessible_name(crate::localization::text(control.label()));
                if field.changed() {
                    draft.punch_crossfade_edited = true;
                }
            });
        }
        Control::DpeMinLength => {
            ui.horizontal(|ui| {
                ui.label(label(control.label()));
                let field = ui.add(egui::DragValue::new(&mut draft.dpe_min_length_minutes).range(0.0..=600.0).suffix(" min"));
                field.clone().accessible_name(crate::localization::text(control.label()));
                if field.changed() {
                    draft.dpe_min_length_edited = true;
                }
            });
        }
        Control::RecordInputDelay => {
            ui.horizontal(|ui| {
                ui.label(label(control.label()));
                let field = ui.add(egui::DragValue::new(&mut draft.record_input_delay).range(0..=10_000_000).suffix(" samples"));
                field.clone().accessible_name(crate::localization::text(control.label()));
                if field.changed() {
                    draft.record_input_delay_edited = true;
                }
            });
        }
        Control::MidiRecordOffset => {
            ui.horizontal(|ui| {
                ui.label(label(control.label()));
                let field = ui.add(egui::DragValue::new(&mut draft.midi_record_offset).range(-10_000_000..=10_000_000).suffix(" samples"));
                field.clone().accessible_name(crate::localization::text(control.label()));
                if field.changed() {
                    draft.midi_record_offset_edited = true;
                }
            });
        }
        Control::ReleaseInputOnDisarm => {
            ui.checkbox(&mut draft.release_input_on_disarm, label(control.label()));
        }
        Control::AfterWrite => {
            egui::ComboBox::new(id, label(control.label())).selected_text(crate::localization::text(draft.after_write.label())).show_ui(ui, |ui| {
                for mode in AfterWrite::ALL {
                    ui.selectable_value(&mut draft.after_write, mode, crate::localization::text(mode.label()));
                }
            });
        }
        Control::TrimCoalesce => {
            egui::ComboBox::new(id, label(control.label())).selected_text(label(draft.trim_coalesce.label())).show_ui(ui, |ui| {
                for mode in TrimCoalesce::ALL {
                    ui.selectable_value(&mut draft.trim_coalesce, mode, label(mode.label()));
                }
            });
        }
        Control::IncludeSendsInTrim => {
            ui.checkbox(&mut draft.include_sends_in_trim, label(control.label()));
        }
        Control::NoiseBurstProtection => {
            ui.checkbox(&mut draft.noise_burst_protection, label(control.label()));
        }
        Control::MuteArmedWhileStopped => {
            ui.checkbox(&mut draft.mute_armed_while_stopped, label(control.label()));
        }
        Control::ProjectCacheLocation => {
            draft.choose_cache_requested |=
                ui.add_enabled(draft.can_choose_cache_folder, egui::Button::new(label("Change Project Media Cache Location"))).clicked();
        }
        Control::SaveLogs => {
            draft.save_logs_requested |= ui.add_enabled(draft.can_save_logs, egui::Button::new(label(control.label()))).clicked();
        }
        Control::ConsoleMonitorIndicators => {
            ui.checkbox(&mut draft.console_monitor_indicators, label(control.label()));
        }
        Control::EnableAutomationInRecord => {
            ui.checkbox(&mut draft.enable_automation_in_record, label(control.label()));
        }
        Control::AllowLatchPrimeInStop => {
            ui.checkbox(&mut draft.allow_latch_prime_in_stop, label(control.label()));
        }
        Control::AutomationMatchTime => {
            ui.horizontal(|ui| {
                let caption = ui.label(label(control.label()));
                ui.add(
                    egui::DragValue::new(&mut draft.automation_match_ms).range(0..=MAX_AUTOMATION_MATCH_MS).suffix(crate::localization::text(" ms")),
                )
                .labelled_by(caption.id);
            });
        }
        Control::ThinAutomationAfterPass => {
            ui.checkbox(&mut draft.thin_automation_after_pass, label(control.label()));
        }
        Control::AutomationThinTolerance => {
            ui.horizontal(|ui| {
                let caption = ui.label(label(control.label()));
                let tolerance = egui::DragValue::new(&mut draft.automation_thin_tolerance)
                    .range(0.0..=100.0)
                    .speed(0.01)
                    .suffix(crate::localization::text(" dB"));
                ui.add_enabled(draft.thin_automation_after_pass, tolerance).labelled_by(caption.id);
            });
        }
        Control::AutoArmPluginAutomation => {
            ui.checkbox(&mut draft.auto_arm_plugin_automation, label(control.label()))
                .on_hover_text(crate::localization::text("Arm continuous controls when adding a built-in insert."));
        }
        Control::EnableCheckpoints => {
            ui.add_enabled_ui(!cfg!(target_arch = "wasm32"), |ui| {
                ui.checkbox(&mut draft.checkpoints.enabled, label(control.label()));
            });
        }
        Control::SessionBackupRetention => {
            ui.add_enabled_ui(!cfg!(target_arch = "wasm32"), |ui| {
                ui.horizontal(|ui| {
                    let label = ui.label(label(control.label()));
                    ui.add(egui::DragValue::new(&mut draft.checkpoints.keep_backups).range(1..=soundcraft_engine::io::MAX_SESSION_BACKUP_LIMIT))
                        .labelled_by(label.id);
                });
            });
        }
        Control::CheckpointMinutes => {
            ui.add_enabled_ui(!cfg!(target_arch = "wasm32"), |ui| {
                ui.horizontal(|ui| {
                    let label = ui.label(label(control.label()));
                    ui.add(egui::DragValue::new(&mut draft.checkpoints.minutes).range(1..=CheckpointPreferences::MAX_MINUTES)).labelled_by(label.id);
                    ui.label(crate::localization::text("Minutes"));
                });
            });
        }
        Control::BackForwardTimeScale => {
            let kind = std::mem::discriminant(&draft.transport_step);
            let current = TRANSPORT_STEP_UNITS.iter().find(|(_, step)| std::mem::discriminant(step) == kind).map_or("Seconds", |(name, _)| *name);
            egui::ComboBox::new(id, label("Back/Forward Time Scale")).selected_text(crate::localization::text(current)).show_ui(ui, |ui| {
                for (name, default) in TRANSPORT_STEP_UNITS {
                    if ui.selectable_label(name == current, crate::localization::text(name)).clicked() && name != current {
                        draft.transport_step = default;
                    }
                }
            });
        }
        Control::BackForwardAmount => {
            let (value, unit) = match &mut draft.transport_step {
                TransportStep::Seconds(seconds) => (egui::DragValue::new(seconds).range(0.0..=TransportStep::MAX_SECONDS).speed(0.05), "Seconds"),
                TransportStep::Bars(bars) => (egui::DragValue::new(bars).range(1..=TransportStep::MAX_MUSICAL), "Bars"),
                TransportStep::QuarterNotes(notes) => (egui::DragValue::new(notes).range(1..=TransportStep::MAX_MUSICAL), "Quarter notes"),
            };
            ui.horizontal(|ui| {
                let caption = ui.label(label("Back/Forward Amount"));
                ui.add(value).labelled_by(caption.id);
                ui.label(crate::localization::text(unit));
            });
        }
        Control::ConvertImportedWavToBwf => {
            ui.checkbox(&mut draft.convert_imported_wav_to_bwf, label(control.label()));
        }
        Control::HiddenTrackNumbers => {
            ui.checkbox(&mut draft.keep_hidden_track_numbers, label(HIDDEN_TRACK_NUMBERS_LABEL));
        }
        Control::EditFollowsClipList => {
            ui.checkbox(&mut draft.edit_selection_follows_clip_list, label(EDIT_FOLLOWS_CLIP_LIST_LABEL));
        }
        Control::Check(text) => {
            let mut value = false;
            ui.add_enabled(false, egui::Checkbox::new(&mut value, label(text)))
                .on_disabled_hover_text(crate::localization::text("This preference is not available yet."));
        }
        Control::Choice(text, value) => {
            ui.add_enabled_ui(false, |ui| {
                egui::ComboBox::new(id, label(text)).selected_text(crate::localization::text(value)).show_ui(ui, |_| {});
            })
            .response
            .on_disabled_hover_text(crate::localization::text("This preference is not available yet."));
        }
        Control::Value(text, value) => {
            ui.add_enabled_ui(false, |ui| {
                ui.horizontal(|ui| {
                    let caption = ui.label(label(text));
                    let mut shown = crate::localization::text(value).to_string();
                    ui.add(egui::TextEdit::singleline(&mut shown).desired_width(96.0)).labelled_by(caption.id);
                });
            })
            .response
            .on_disabled_hover_text(crate::localization::text("This preference is not available yet."));
        }
        Control::Button(text) => {
            ui.add_enabled(false, egui::Button::new(label(text)))
                .on_disabled_hover_text(crate::localization::text("This preference is not available yet."));
        }
        Control::Radios(text, values) => {
            ui.add_enabled_ui(false, |ui| {
                ui.label(label(text));
                let mut selected = 0usize;
                ui.indent(id, |ui| {
                    for (value_index, value) in values.iter().enumerate() {
                        ui.radio_value(&mut selected, value_index, crate::localization::text(value));
                    }
                });
            })
            .response
            .on_disabled_hover_text(crate::localization::text("This preference is not available yet."));
        }
    }
}

/// Selects a page from the platform's primary-modifier plus number shortcuts.
fn select_page_from_keyboard(ctx: &egui::Context, page: &mut PreferencesPage) {
    let mac = ctx.os() == egui::os::OperatingSystem::Mac;
    let keys = [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9];
    let selected = ctx.input(|input| {
        input.events.iter().find_map(|event| match event {
            egui::Event::Key { key, pressed: true, repeat: false, modifiers, .. } if page_modifiers(*modifiers, mac) => {
                keys.iter().position(|candidate| candidate == key)
            }
            _ => None,
        })
    });
    if let Some(index) = selected.and_then(|index| PreferencesPage::ALL.get(index).copied()) {
        *page = index;
    }
}

/// Reports whether modifiers represent the platform-specific page shortcut chord.
fn page_modifiers(modifiers: Modifiers, mac: bool) -> bool {
    !modifiers.alt && !modifiers.shift && if mac { modifiers.command && !modifiers.ctrl } else { modifiers.command && modifiers.ctrl }
}

/// Reports whether a page title, section or control matches the search terms.
fn page_matches(page: PreferencesPage, search: &str) -> bool {
    text_matches(&bilingual(page.label()), search)
        || page.sections().iter().any(|section| {
            text_matches(&bilingual(section.title), search)
                || section.controls.iter().copied().any(|control| text_matches(&control.search_text(), search))
        })
}

/// A source string followed by its translation, so a search finds either language.
fn bilingual(source: &str) -> String {
    let translated = crate::localization::text(source);
    if translated == source { source.to_owned() } else { format!("{source} {translated}") }
}

/// Performs a case-insensitive AND match over whitespace-separated search terms.
fn text_matches(text: &str, search: &str) -> bool {
    let search = search.trim();
    if search.is_empty() {
        return false;
    }
    let text = text.to_lowercase();
    search.split_whitespace().all(|term| text.contains(&term.to_lowercase()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT, Queryable};
    use soundcraft_engine::Engine;

    /// Whether a preference value is a plain number or unit amount that needs no translation.
    fn is_numeric(value: &str) -> bool {
        value.chars().next().is_none_or(|c| c.is_ascii_digit() || matches!(c, '−' | '-' | '—' | '.' | ' ' | '|'))
    }

    #[test]
    fn every_preference_text_has_a_portuguese_translation() {
        let mut missing = Vec::new();
        let mut check = |text: &str| {
            if !is_numeric(text) && !crate::localization::has_pt_br_entry(text) {
                missing.push(text.to_owned());
            }
        };
        for page in PreferencesPage::ALL {
            check(page.label());
            for section in page.sections() {
                check(section.title);
                for control in section.controls {
                    check(control.label());
                    match *control {
                        Control::Choice(_, value) | Control::Value(_, value) => check(value),
                        Control::Radios(_, values) => values.iter().for_each(|v| check(v)),
                        _ => {}
                    }
                }
            }
        }
        // Names that are the same in both languages are listed by the catalog as identity entries.
        assert!(missing.is_empty(), "preference texts without a pt-BR entry: {missing:?}");
    }

    #[test]
    fn preference_search_matches_both_languages() {
        let _scope = crate::localization::enter(crate::localization::Language::PortugueseBrazil);
        let control = Control::Check("Auto Backup");
        assert!(text_matches(&control.search_text(), crate::localization::Language::PortugueseBrazil.text("Auto Backup")));
        assert!(text_matches(&control.search_text(), "auto backup"));
        assert!(!text_matches(&control.search_text(), "mixagem"));
    }

    fn tooltip_text_count(h: &Harness<SoundApp>, matches: impl Fn(&str) -> bool) -> usize {
        h.output().shapes.iter().filter(|shape| matches!(&shape.shape, egui::Shape::Text(text) if matches(&text.galley.job.text))).count()
    }

    #[test]
    fn toolbar_function_tips_and_truncated_track_names_follow_independent_saved_preferences() {
        const NAME: &str = "Narration reference track with an intentionally long field name";
        const TRIM: &str = "Trim (F6)";
        let size = egui::vec2(1400.0, 920.0);
        let default_settings: crate::UiState = serde_json::from_value(json!({})).unwrap();
        assert!(default_settings.tooltips.functions && default_settings.tooltips.details);
        let mut settings = default_settings;
        for (functions, details) in [(false, true), (true, false)] {
            let mut h = preferences_harness(size);
            {
                let app = h.state_mut();
                app.ui.tooltips = settings.tooltips;
                app.ui.preferences_page = PreferencesPage::Display;
                app.preferences.search = "Tool Tips".into();
            }
            h.run_steps(4);
            if settings.tooltips.functions != functions {
                h.get_by_label("Function Tool Tips").click();
                h.run_steps(2);
            }
            if settings.tooltips.details != details {
                h.get_by_label("Detailed Tool Tips").click();
                h.run_steps(2);
            }
            assert_eq!(h.state().ui.tooltips, settings.tooltips);
            h.get_by_label("OK").click();
            h.run_steps(2);
            assert_eq!(h.state().ui.tooltips, crate::widgets::TooltipSettings { functions, details });
            assert!(h.state_mut().take_recent_changed());
            settings = serde_json::from_slice(&serde_json::to_vec(&h.state().ui).unwrap()).unwrap();

            let mut reopened = preferences_harness(size);
            let app = reopened.state_mut();
            app.ui = settings.clone();
            assert!(!app.ui.show_preferences);
            let track = app.run("track.new", json!({"name": NAME})).unwrap()["tracks"][0].as_u64().unwrap();
            reopened.run_steps(4);
            reopened.get_by_label(TRIM).hover();
            reopened.run_steps(5);
            let trim_hint = |text: &str| text.contains("Shift-drag an audio edge to audition the trim");
            assert_eq!(tooltip_text_count(&reopened, trim_hint) > 0, functions);

            reopened.remove_cursor();
            reopened.run_steps(4);
            let without_hover = tooltip_text_count(&reopened, |text| text == NAME);
            let [left, top, _, _] = reopened.state().edit_layout.rows.iter().find(|(id, _)| *id == track).unwrap().1;
            reopened.hover_at(egui::pos2(left + 40.0, top + 8.0));
            reopened.run_steps(5);
            assert_eq!(tooltip_text_count(&reopened, |text| text == NAME) > without_hover, details);

            reopened.get_by_label(TRIM).click();
            reopened.run_steps(2);
            assert_eq!(reopened.state().engine.session().edit.tool, soundcraft_model::Tool::Trim);
        }
    }

    #[test]
    fn sends_default_is_found_by_its_label_and_levels_in_both_languages() {
        let _scope = crate::localization::enter(crate::localization::Language::PortugueseBrazil);
        let text = Control::SendsDefault.search_text();
        assert!(text_matches(&text, "sends default"), "English label");
        assert!(text_matches(&text, crate::localization::Language::PortugueseBrazil.text("Sends Default to")), "pt-BR label");
        assert!(text_matches(&text, "0 dB"), "a level");
        assert!(!text_matches(&text, "mixagem"));
    }

    /// Creates a complete application harness with Preferences already open.
    fn preferences_harness(size: egui::Vec2) -> Harness<'static, SoundApp> {
        let mut app = SoundApp::new(Engine::default(), None, crate::Services::default());
        app.ui.show_preferences = true;
        Harness::builder().with_context_setup(crate::framework::install_headless).with_size(size).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            app,
        )
    }

    #[test]
    fn plugin_menu_grouping_is_committed_as_a_desktop_preference() {
        let mut h = preferences_harness(egui::vec2(1_400.0, 1_050.0));
        h.state_mut().preferences.search = "Organize Plugin Menus By".into();
        h.run_steps(4);
        h.get_by_role_and_label(egui::Role::ComboBox, "Organize Plugin Menus By").click();
        h.run_steps(2);
        h.get_by_label("Category & Manufacturer").click();
        h.run_steps(2);
        assert_eq!(h.state().ui.plugin_menu_organization, PluginMenuOrganization::Format);
        h.get_by_label("OK").click();
        h.run_steps(2);
        assert!(h.state_mut().take_recent_changed());
        let reopened: crate::UiState = serde_json::from_value(serde_json::to_value(&h.state().ui).unwrap()).unwrap();
        assert_eq!(reopened.plugin_menu_organization, PluginMenuOrganization::CategoryAndManufacturer);
    }

    #[test]
    fn preferred_effects_reopen_from_the_insert_menu_after_restart() {
        let mut h = preferences_harness(egui::vec2(1_400.0, 1_050.0));
        h.state_mut().ui.preferences_page = PreferencesPage::Mixing;
        h.run_steps(4);
        for (setting, effect) in [("Default EQ", "EQ 1-Band"), ("Default Dynamics", "De-Esser")] {
            h.get_by_role_and_label(egui::Role::ComboBox, setting).click();
            h.run_steps(2);
            h.get_by_label(effect).click();
            h.run_steps(2);
        }
        assert!(h.state().ui.default_eq.is_none());
        assert!(h.state().ui.default_dynamics.is_none());
        h.get_by_label("OK").click();
        h.run_steps(3);
        assert_eq!(h.state().ui.default_eq.as_deref(), Some("eq_1band"));
        assert_eq!(h.state().ui.default_dynamics.as_deref(), Some("de_esser"));
        assert!(h.state_mut().take_recent_changed());
        assert!(!h.state().engine.is_dirty());

        let saved = serde_json::to_vec(&h.state().ui).unwrap();
        let mut reopened = SoundApp::new(Engine::default(), None, crate::Services::default());
        reopened.ui = serde_json::from_slice(&saved).unwrap();
        let track =
            reopened.engine.session_mut().add_track(soundcraft_model::TrackKind::Audio, soundcraft_model::ChannelFormat::Stereo, Some("Vocal"));
        let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(egui::vec2(1_400.0, 900.0)).build_ui_state(
            move |ui, app| {
                app.logic(&ui.ctx().clone());
                for (slot, label) in ["Insert A", "Insert B"].into_iter().enumerate() {
                    ui.menu_button(label, |ui| crate::mix_window::plugin_menu(app, ui, track, slot, false));
                }
            },
            reopened,
        );
        h.run_steps(4);
        for (slot, (insert, shortcut, effect)) in
            [("Insert A", "Default EQ · EQ 1-Band", "eq_1band"), ("Insert B", "Default Dynamics · De-Esser", "de_esser")].into_iter().enumerate()
        {
            h.get_by_label(insert).click();
            h.run_steps(2);
            h.get_by_label(shortcut).click();
            h.run_steps(2);
            let inserts = &h.state().engine.session().track(track).unwrap().mixer.inserts;
            assert_eq!(inserts[slot].as_ref().unwrap().plugin, effect);
            assert!(h.state().ui.plugin_windows.contains(&(track, slot)));
        }
    }

    #[test]
    fn global_midi_playback_offset_applies_a_signed_sample_value() {
        let mut h = preferences_harness(egui::vec2(1280.0, 1000.0));
        h.state_mut().ui.preferences_page = PreferencesPage::Midi;
        h.run_steps(4);
        h.get_by_role_and_label(egui::Role::SpinButton, "Global MIDI Playback Offset").set_value_accesskit(-480.0);
        h.run_steps(2);
        assert_eq!(soundcraft_mix::global_midi_playback_offset(h.state().engine.session()), 0);
        h.get_by_label("OK").click();
        h.run_steps(3);
        assert_eq!(h.state_mut().run("setup.midi_playback_offset", json!({})).unwrap()["samples"], -480);
        assert!(h.state_mut().run("setup.midi_playback_offset", json!({"samples": 0.5})).is_err());
        assert_eq!(soundcraft_mix::global_midi_playback_offset(h.state().engine.session()), -480);
    }

    #[test]
    fn take_placement_preferences_apply_overlap_preservation() {
        let mut h = preferences_harness(egui::vec2(1280.0, 1000.0));
        h.state_mut().ui.preferences_page = PreferencesPage::Editing;
        h.run_steps(4);
        h.get_by_label("Send Fully Overlapped Clips to a Playlist While Editing").click();
        h.get_by_label("Send Fully Overlapped Clips to a Playlist While Recording").click();
        h.get_by_role_and_label(egui::Role::SpinButton, "Punch Recording Crossfade Length").focus();
        h.key_press(egui::Key::ArrowUp);
        h.run_steps(2);
        h.get_by_label("OK").click();
        h.run_steps(3);
        let edit = &h.state().engine.session().edit;
        assert!(edit.flag(soundcraft_engine::edit::PRESERVE_OVERLAP_EDIT), "editing preservation is applied");
        assert!(edit.flag(soundcraft_engine::edit::PRESERVE_OVERLAP_RECORD), "recording preservation is applied");
        assert!(edit.value("edit.punch_crossfade_samples", 0.0) > 0.0, "the crossfade widget applies its command");

        h.state_mut().ui.show_preferences = true;
        h.state_mut().ui.preferences_page = PreferencesPage::Operation;
        h.run_steps(3);
        h.get_by_label("Create New Playlists when Loop Recording").click();
        h.get_by_role_and_label(egui::Role::SpinButton, "Destructive Punch File Length").focus();
        h.key_press(egui::Key::ArrowUp);
        h.run_steps(2);
        h.get_by_label("OK").click();
        h.run_steps(3);
        let edit = &h.state().engine.session().edit;
        assert!(edit.flag("options.loop_takes_single_playlist"), "the loop playlist widget applies its command");
        assert!(edit.value("options.dpe_min_length_samples", 0.0) > 0.0, "the DPE length widget applies its command");
    }

    #[test]
    fn record_delay_preferences_drive_their_controls_and_apply_the_commands() {
        let mut h = preferences_harness(egui::vec2(1280.0, 1000.0));
        h.state_mut().ui.preferences_page = PreferencesPage::Editing;
        h.run_steps(4);
        h.get_by_role_and_label(egui::Role::SpinButton, "Record Input Delay").set_value_accesskit(240.0);
        h.run_steps(2);
        h.get_by_label("OK").click();
        h.run_steps(3);
        assert_eq!(soundcraft_engine::io::input_delay(h.state().engine.session()), 240);

        h.state_mut().ui.show_preferences = true;
        h.state_mut().ui.preferences_page = PreferencesPage::Midi;
        h.run_steps(3);
        h.get_by_role_and_label(egui::Role::SpinButton, "MIDI Record Offset").set_value_accesskit(-120.0);
        h.run_steps(2);
        h.get_by_label("OK").click();
        h.run_steps(3);
        assert_eq!(soundcraft_engine::io::record_offset(&h.state().engine.session().edit), -120);
    }

    #[test]
    fn midi_merge_release_changes_only_when_the_preferences_are_applied() {
        let mut h = preferences_harness(egui::vec2(1280.0, 1000.0));
        h.state_mut().ui.preferences_page = PreferencesPage::Midi;
        h.run_steps(4);
        h.get_by_role_and_label(egui::Role::ComboBox, "MIDI Merge Release Mode").click();
        h.run_steps(3);
        h.get_by_label("Latch").click();
        h.run_steps(3);
        assert_eq!(MidiMergeRelease::of(&h.state().engine.session().edit), MidiMergeRelease::UntilNextEvent);
        h.get_by_label("OK").click();
        h.run_steps(3);
        assert_eq!(MidiMergeRelease::of(&h.state().engine.session().edit), MidiMergeRelease::Latch);
    }

    /// The Metering page edits the session profile only on Apply: linked types move together,
    /// and after unlinking the master type can differ from the track type.
    #[test]
    fn meter_profile_preferences_apply_linked_and_independent_types() {
        let mut h = preferences_harness(egui::vec2(1_280.0, 1_000.0));
        h.state_mut().ui.preferences_page = PreferencesPage::Metering;
        h.run_steps(4);
        assert_eq!(MeterConfig::from_edit(&h.state().engine.session().edit).track_kind, MeterKind::Peak);

        h.get_by_role_and_label(egui::Role::ComboBox, "Track Meters").click();
        h.run_steps(2);
        h.get_by_label("Integrating").click();
        h.run_steps(2);
        assert_eq!(
            MeterConfig::from_edit(&h.state().engine.session().edit).track_kind,
            MeterKind::Peak,
            "the open draft does not edit the session before Apply"
        );
        h.get_by_label("OK").click();
        h.run_steps(3);
        let linked = MeterConfig::from_edit(&h.state().engine.session().edit);
        assert_eq!(linked.track_kind, MeterKind::Integrating);
        assert_eq!(linked.master_kind, MeterKind::Integrating, "linked types follow together");

        h.state_mut().ui.show_preferences = true;
        h.state_mut().ui.preferences_page = PreferencesPage::Metering;
        h.run_steps(3);
        h.get_by_label("Track and Master Meter Types Linked").click();
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::ComboBox, "Master Meters").click();
        h.run_steps(2);
        h.get_by_label("Peak").click();
        h.run_steps(2);
        h.get_by_label("OK").click();
        h.run_steps(3);
        let independent = MeterConfig::from_edit(&h.state().engine.session().edit);
        assert!(!independent.linked);
        assert_eq!(independent.track_kind, MeterKind::Integrating, "the track type is unchanged");
        assert_eq!(independent.master_kind, MeterKind::Peak, "the unlinked master type changed alone");
    }

    /// Search includes page, section, control, choice and value text.
    #[test]
    fn search_matches_pages_sections_labels_and_values() {
        assert!(page_matches(PreferencesPage::Display, "theme"));
        assert!(page_matches(PreferencesPage::Editing, "zoom selection"));
        assert!(page_matches(PreferencesPage::Metering, "integrating"));
        assert!(page_matches(PreferencesPage::Synchronization, "linked systems"));
        assert!(!page_matches(PreferencesPage::Midi, "waveform cache"));
    }

    /// Implemented preferences use commands without becoming document edits.
    #[test]
    fn applying_live_preferences_uses_ui_commands_without_dirtying_the_session() {
        let mut app = SoundApp::new(Engine::default(), None, crate::Services::default());
        assert_eq!(app.ui.theme, ThemeMode::Dark);
        assert!(app.run("ui.theme", json!({"mode": ThemeMode::Light.id()})).is_ok());
        assert!(app.run("ui.reduce_visual_effects", json!({"mode": "playback"})).is_ok());
        assert!(app.run("ui.undo_levels", json!({"levels": 32})).is_ok());
        assert!(app.run("ui.sends_default", json!({"level": "0"})).is_ok());
        assert_eq!(app.ui.theme, ThemeMode::Light);
        assert_eq!(app.ui.reduce_visual_effects, ReduceVisualEffects::Playback);
        assert_eq!((app.ui.undo_levels, app.engine.history_limit), (32, 32));
        assert_eq!(app.ui.sends_default, SendsDefault::Unity);
        assert!(!app.engine.is_dirty());
    }

    /// An unchanged open draft follows newer scripted values instead of restoring stale ones.
    #[test]
    fn unchanged_draft_tracks_live_commands_before_apply() {
        let mut harness = preferences_harness(egui::vec2(1280.0, 1000.0));
        harness.run_steps(4);
        {
            let app = harness.state_mut();
            assert!(app.run("ui.theme", json!({"mode": ThemeMode::Light.id()})).is_ok());
            assert!(app.run("ui.reduce_visual_effects", json!({"mode": "always"})).is_ok());
            assert!(app.run("ui.undo_levels", json!({"levels": 17})).is_ok());
            assert!(app.run("ui.sends_default", json!({"level": "0"})).is_ok());
            assert!(app.run("ui.set", json!({"delay_time_mode": "milliseconds"})).is_ok());
        }
        harness.run_steps(2);
        harness.get_by_label("OK").click();
        harness.run_steps(2);

        let app = harness.state();
        assert_eq!(app.ui.theme, ThemeMode::Light);
        assert_eq!(app.ui.reduce_visual_effects, ReduceVisualEffects::Always);
        assert_eq!((app.ui.undo_levels, app.engine.history_limit), (17, 17));
        assert_eq!(app.ui.sends_default, SendsDefault::Unity);
        assert_eq!(app.ui.delay_time_mode, DelayTimeMode::Milliseconds);
        assert!(!app.ui.show_preferences);
    }

    /// Fields edited in the window win over later live changes while untouched fields follow them.
    #[test]
    fn draft_sync_preserves_only_user_edited_fields() {
        let mut app = SoundApp::new(Engine::default(), None, crate::Services::default());
        let mut draft = PreferencesDraft::from_live(&app);
        let before = draft;
        draft.theme = ThemeMode::Light;
        draft.remember_user_edits(before);

        app.ui.theme = ThemeMode::System;
        app.ui.reduce_visual_effects = ReduceVisualEffects::Always;
        app.ui.undo_levels = 17;
        app.ui.sends_default = SendsDefault::Unity;
        draft.sync_unedited_from_live(&app);

        assert_eq!(draft.theme, ThemeMode::Light);
        assert_eq!(draft.reduce_visual_effects, ReduceVisualEffects::Always);
        assert_eq!(draft.undo_levels, 17);
        assert_eq!(draft.sends_default, SendsDefault::Unity);
    }

    /// Command inputs reject unknown modes and bound undo depth safely.
    #[test]
    fn live_preferences_reject_or_clamp_hostile_values() {
        let mut app = SoundApp::new(Engine::default(), None, crate::Services::default());
        assert!(app.run("ui.reduce_visual_effects", json!({"mode": "sometimes"})).is_err());
        assert_eq!(app.run("ui.undo_levels", json!({"levels": 10_000})).unwrap()["levels"], 64);
    }

    /// The Setup menu maps to the same scriptable command as every other entry point.
    #[test]
    fn setup_menu_opens_preferences_through_the_catalog_command() {
        let aliases = crate::menus::ui_aliases();
        assert_eq!(crate::menus::command_for_path("Setup > Preferences...", &aliases).as_deref(), Some("setup.preferences"));
        let mut app = SoundApp::new(Engine::default(), None, crate::Services::default());
        assert_eq!(app.run("setup.preferences", json!({"value": true})), Ok(json!({"value": true})));
        assert!(app.ui.show_preferences);
    }

    /// Closing by command cannot leak staged values into a later window instance.
    #[test]
    fn command_closes_discard_staged_preferences_before_a_reopen() {
        let mut app = SoundApp::new(Engine::default(), None, crate::Services::default());
        app.ui.show_preferences = true;
        app.preferences.search = "theme".into();
        let mut draft = PreferencesDraft::from_live(&app);
        draft.theme = ThemeMode::Light;
        draft.reduce_visual_effects = ReduceVisualEffects::Always;
        draft.undo_levels = 1;
        app.preferences.draft = Some(draft);

        assert_eq!(app.run("setup.preferences", json!({})), Ok(json!({"value": false})));
        assert!(app.preferences.draft.is_none());
        assert!(app.preferences.search.is_empty());
        assert_eq!(app.run("setup.preferences", json!({})), Ok(json!({"value": true})));

        app.preferences.search = "undo".into();
        app.preferences.draft = Some(draft);
        assert!(app.run("window.close", json!({})).is_ok());
        assert!(app.preferences.draft.is_none());
        assert!(app.preferences.search.is_empty());
    }

    /// A broad scripted UI-state replacement also discards the closed window before another
    /// command can reopen it, even when no UI frame runs between the two commands.
    #[test]
    fn ui_set_close_then_immediate_reopen_starts_without_the_canceled_draft() {
        let mut app = SoundApp::new(Engine::default(), None, crate::Services::default());
        app.ui.show_preferences = true;
        app.preferences.search = "undo".into();
        let mut draft = PreferencesDraft::from_live(&app);
        draft.theme = ThemeMode::Light;
        draft.undo_levels = 1;
        app.preferences.draft = Some(draft);

        assert!(app.run("ui.set", json!({"show_preferences": false})).is_ok());
        assert_eq!(app.run("setup.preferences", json!({"value": true})), Ok(json!({"value": true})));

        assert!(app.ui.show_preferences);
        assert!(app.preferences.draft.is_none());
        assert!(app.preferences.search.is_empty());
        assert_eq!(app.ui.theme, ThemeMode::Dark);
        assert_eq!(app.ui.undo_levels, 64);
    }

    /// Window-layout recall preserves live preferences and drafts, including with legacy snapshots.
    #[test]
    fn configuration_recall_preserves_live_preferences_and_draft() {
        for open in [false, true] {
            for legacy in [false, true] {
                let mut app = SoundApp::new(Engine::default(), None, crate::Services::default());
                app.ui.show_preferences = !open;
                app.ui.preferences_page = PreferencesPage::Midi;
                app.ui.preferences_window_pos = Some([600.0, 100.0]);
                app.ui.theme = ThemeMode::Light;
                app.ui.undo_levels = 1;
                app.ui.narrow_mix = true;
                app.run("window.config_new", json!({})).unwrap();
                let mut saved = app.ui.configurations[0].1.clone();
                if legacy {
                    let fields = saved.as_object_mut().unwrap();
                    for key in ["show_preferences", "preferences_page", "preferences_window_pos", "reduce_visual_effects", "undo_levels"] {
                        fields.remove(key);
                    }
                }

                app.ui.show_preferences = open;
                app.ui.preferences_page = PreferencesPage::Editing;
                app.ui.preferences_window_pos = Some([123.0, 45.0]);
                app.ui.theme = ThemeMode::System;
                app.ui.reduce_visual_effects = ReduceVisualEffects::Always;
                app.ui.undo_levels = 3;
                app.ui.narrow_mix = false;
                if open {
                    let mut draft = PreferencesDraft::from_live(&app);
                    draft.theme = ThemeMode::Dark;
                    draft.theme_edited = true;
                    app.preferences.draft = Some(draft);
                    app.preferences.search = "current draft".into();
                    app.preferences.popup_open = true;
                }
                for _ in 0..5 {
                    app.engine.execute("track.new", &json!({})).unwrap();
                }
                assert!(app.engine.undo());
                assert!(app.engine.undo());
                app.engine.mark_clean();
                let document = app.engine.session_arc();

                crate::windows::recall_configuration(&mut app, &saved).unwrap();
                assert_eq!(app.ui.show_preferences, open);
                assert_eq!(app.ui.preferences_page, PreferencesPage::Editing);
                assert_eq!(app.ui.preferences_window_pos, Some([123.0, 45.0]));
                assert_eq!(app.ui.theme, ThemeMode::System);
                assert_eq!(app.ui.reduce_visual_effects, ReduceVisualEffects::Always);
                assert_eq!((app.ui.undo_levels, app.engine.history_limit), (3, 3));
                assert_eq!(app.engine.undo_history().len(), 3);
                assert!(!app.engine.can_redo(), "the current history cap applies immediately");
                assert!(std::sync::Arc::ptr_eq(&document, &app.engine.session_arc()));
                assert!(!app.engine.is_dirty());
                assert!(app.ui.narrow_mix, "window layout itself is still recalled");
                assert_eq!(app.ui.configurations.len(), 1);
                assert_eq!(app.preferences.draft.is_some(), open);
                assert_eq!(app.preferences.popup_open, open);
                assert_eq!(app.preferences.search, if open { "current draft" } else { "" });
                if open {
                    let draft = app.preferences.draft.unwrap();
                    assert_eq!(draft.theme, ThemeMode::Dark);
                    assert!(draft.theme_edited);
                    assert_eq!(draft.reduce_visual_effects, ReduceVisualEffects::Always);
                    assert_eq!(draft.undo_levels, 3);
                }
            }
        }
    }

    /// Recalling a layout clamps hostile current history settings before synchronizing the engine.
    #[test]
    fn configuration_recall_bounds_the_current_history_limit() {
        let saved = serde_json::to_value(crate::UiState::default()).unwrap();
        for (requested, expected) in [(0, 1), (usize::MAX, 64)] {
            let mut app = SoundApp::new(Engine::default(), None, crate::Services::default());
            app.ui.undo_levels = requested;
            crate::windows::recall_configuration(&mut app, &saved).unwrap();
            assert_eq!((app.ui.undo_levels, app.engine.history_limit), (expected, expected));
        }
    }

    /// Enter belongs to the focused search field and must not apply its window.
    #[test]
    fn enter_in_search_does_not_apply_or_close_preferences() {
        let mut harness = preferences_harness(egui::vec2(1280.0, 1000.0));
        harness.run_steps(4);
        harness.ctx.memory_mut(|memory| memory.request_focus(egui::Id::unique("preferences_search")));
        harness.run_steps(1);
        assert!(harness.ctx.memory(|memory| memory.has_focus(egui::Id::unique("preferences_search"))));
        let state = harness.state_mut();
        state.preferences.draft.as_mut().unwrap().theme = ThemeMode::Light;

        harness.key_press(Key::Enter);
        harness.run_steps(2);

        assert!(harness.state().ui.show_preferences);
        assert_eq!(harness.state().ui.theme, ThemeMode::Dark);
    }

    /// Enter cannot replace a Cancel button action received in the same frame.
    #[test]
    fn enter_and_cancel_in_the_same_frame_discard_the_draft() {
        let mut harness = preferences_harness(egui::vec2(1280.0, 1000.0));
        harness.run_steps(4);
        harness.state_mut().preferences.draft.as_mut().unwrap().theme = ThemeMode::Light;

        harness.get_by_label("Cancel").click();
        harness.key_press(Key::Enter);
        harness.run_steps(2);

        assert!(!harness.state().ui.show_preferences);
        assert_eq!(harness.state().ui.theme, ThemeMode::Dark);
    }

    /// Choosing 0 dB for Sends Default to applies on OK and is discarded on Cancel (#1423).
    #[test]
    fn sends_default_choice_applies_on_ok_and_not_on_cancel() {
        for (button, expected) in [("OK", SendsDefault::Unity), ("Cancel", SendsDefault::NegativeInfinity)] {
            let mut harness = preferences_harness(egui::vec2(1280.0, 1000.0));
            harness.state_mut().ui.preferences_page = PreferencesPage::Mixing;
            harness.run_steps(4);
            harness.get_by_value("−∞ dB").click();
            harness.run_steps(2);
            harness.get_by_label("0 dB").click();
            harness.run_steps(2);
            assert_eq!(harness.state().ui.sends_default, SendsDefault::NegativeInfinity, "staged until {button}");
            harness.get_by_label(button).click();
            harness.run_steps(2);
            assert_eq!(harness.state().ui.sends_default, expected, "after {button}");
            assert!(!harness.state().ui.show_preferences);
        }
    }

    #[test]
    fn absolute_pan_linking_preference_applies_to_merged_panner_gestures() {
        let mut h = preferences_harness(egui::vec2(1280.0, 1000.0));
        let app = h.state_mut();
        app.ui.preferences_page = PreferencesPage::Mixing;
        app.run("track.new", json!({"rows": [{"name": "First", "format": "mono"}, {"name": "Second", "format": "mono"}]})).unwrap();
        app.run("mix.pan", json!({"track": "First", "pan": -0.5})).unwrap();
        app.run("track.group", json!({"tracks": ["First", "Second"], "mix_controls": ["pan"]})).unwrap();
        let first = app.engine.session().track_by_name("First").unwrap().id;
        let values = |app: &SoundApp| ["First", "Second"].map(|name| app.engine.session().track_by_name(name).unwrap().mixer.pan[0]);
        app.set_pan_merged(first, 0, -0.25, "test-pan-relative");
        assert_eq!(values(app), [-0.25, 0.25]);

        h.run_steps(4);
        h.get_by_label("Use Absolute Pan Linking").click();
        h.run_steps(2);
        assert!(!h.state().ui.absolute_group_pan);
        h.get_by_label("Cancel").click();
        h.run_steps(2);
        assert!(!h.state().ui.absolute_group_pan);

        h.state_mut().ui.show_preferences = true;
        h.run_steps(4);
        h.get_by_label("Use Absolute Pan Linking").click();
        h.run_steps(2);
        h.get_by_label("OK").click();
        h.run_steps(3);
        let app = h.state_mut();
        assert!(app.ui.absolute_group_pan);
        app.set_pan_merged(first, 0, 0.0, "test-pan-absolute");
        assert_eq!(values(app), [0.0, 0.0]);

        let restored: crate::UiState = serde_json::from_value(serde_json::to_value(&app.ui).unwrap()).unwrap();
        assert!(restored.absolute_group_pan);
    }

    #[test]
    fn zoom_toggle_uses_the_applied_range_preference() {
        for (button, collapsed) in [("OK", true), ("Cancel", false)] {
            let mut harness = preferences_harness(egui::vec2(1280.0, 1000.0));
            harness.state_mut().ui.preferences_page = PreferencesPage::Editing;
            harness.run_steps(4);
            harness.get_by_label("Remove Range Selection after Zooming In").click();
            harness.run_steps(2);
            assert!(!harness.state().ui.zoom_toggle.collapse_range);
            harness.get_by_label(button).click();
            harness.run_steps(2);

            let app = harness.state_mut();
            assert_eq!(app.ui.zoom_toggle.collapse_range, collapsed);
            app.run("edit.select", json!({"start": 48_000, "end": 96_000})).unwrap();
            crate::edit_window::zoom_toggle(app);
            assert_eq!(app.engine.session().edit.selection.is_empty(), collapsed);
        }
    }

    #[test]
    fn zoom_toggle_uses_the_applied_track_view_preference() {
        for (button, changes_view) in [("OK", true), ("Cancel", false)] {
            let mut harness = preferences_harness(egui::vec2(1280.0, 1000.0));
            harness.state_mut().ui.preferences_page = PreferencesPage::Editing;
            harness.run_steps(4);
            harness.get_by_value("No Change").click();
            harness.run_steps(2);
            harness.get_by_label("Waveforms and Notes").click();
            harness.run_steps(2);
            assert!(!harness.state().ui.zoom_toggle.waveforms_and_notes);
            harness.get_by_label(button).click();
            harness.run_steps(2);

            let app = harness.state_mut();
            assert_eq!(app.ui.zoom_toggle.waveforms_and_notes, changes_view);
            let audio = app.run("track.new", json!({"name": "Audio"})).unwrap()["tracks"][0].clone();
            let midi = app.run("track.new", json!({"name": "MIDI", "kind": "midi"})).unwrap()["tracks"][0].clone();
            app.run("track.view", json!({"track": audio, "view": "volume"})).unwrap();
            app.run("track.view", json!({"track": midi, "view": "regions"})).unwrap();
            app.run("edit.select", json!({"tracks": [audio, midi], "start": 48_000, "end": 96_000})).unwrap();
            crate::edit_window::zoom_toggle(app);
            let tracks = &app.engine.session().tracks;
            assert_eq!(tracks[0].view, if changes_view { "waveform" } else { "volume" });
            assert_eq!(tracks[1].view, if changes_view { "notes" } else { "regions" });
            crate::edit_window::zoom_toggle(app);
            let tracks = &app.engine.session().tracks;
            assert_eq!((&tracks[0].view[..], &tracks[1].view[..]), ("volume", "regions"));
        }
    }

    #[test]
    fn zoom_toggle_uses_the_applied_separate_grid_preference() {
        let label = "Separate Grid Settings when Zoomed In";
        for (button, separate) in [("OK", true), ("Cancel", false)] {
            let mut harness = preferences_harness(egui::vec2(1280.0, 1000.0));
            harness.state_mut().ui.preferences_page = PreferencesPage::Editing;
            harness.run_steps(4);
            harness.get_by_label(label).click();
            harness.run_steps(2);
            assert!(!harness.state().ui.zoom_toggle.separate_grid);
            harness.get_by_label(button).click();
            harness.run_steps(2);

            let app = harness.state_mut();
            assert_eq!(app.ui.zoom_toggle.separate_grid, separate);
            app.run("view.grid", json!({"value": "1/2"})).unwrap();
            let coarse = app.engine.session().edit.grid;
            app.run("edit.select", json!({"start": 48_000, "end": 96_000})).unwrap();
            crate::edit_window::zoom_toggle(app);
            app.run("view.grid", json!({"value": "1/64"})).unwrap();
            let fine = app.engine.session().edit.grid;
            crate::edit_window::zoom_toggle(app);
            assert_eq!(app.engine.session().edit.grid, if separate { coarse } else { fine });
            crate::edit_window::zoom_toggle(app);
            assert_eq!(app.engine.session().edit.grid, fine);
        }
    }

    #[test]
    fn separated_clip_numbering_follows_the_applied_editing_preference() {
        for (button, numbered) in [("OK", true), ("Cancel", false)] {
            let mut harness = preferences_harness(egui::vec2(1280.0, 1000.0));
            harness.state_mut().ui.preferences_page = PreferencesPage::Editing;
            harness.run_steps(4);
            harness.get_by_label("Auto-Name Separated Clips").click();
            harness.run_steps(2);
            assert!(!harness.state().ui.auto_name_separated_clips);
            harness.get_by_label(button).click();
            harness.run_steps(2);
            assert_eq!(harness.state().ui.auto_name_separated_clips, numbered);

            let app = harness.state_mut();
            let track = app.run("track.new", json!({"kind": "midi"})).unwrap()["tracks"][0].as_u64().unwrap();
            app.run("midi.new_clip", json!({"track": track, "start": 0, "end": 48_000})).unwrap();
            app.run("edit.separate", json!({"tracks": [track], "at": 24_000})).unwrap();
            let clips = app.engine.session().tracks[0].clips();
            assert_eq!(clips.len(), 2);
            assert_eq!(clips[0].name != clips[1].name, numbered);
        }
    }

    #[test]
    fn separate_preserves_the_source_aligned_fade_only_when_the_editing_preference_is_applied() {
        use soundcraft_model::{ChannelFormat, Clip, Fade, FadeShape, FileFormat, TrackKind};

        for (button, preserve) in [("OK", true), ("Cancel", false)] {
            let mut h = preferences_harness(egui::vec2(1600.0, 1000.0));
            h.state_mut().ui.preferences_page = PreferencesPage::Editing;
            h.run_steps(4);
            h.get_by_label("Preserve Fades when Editing").hover();
            h.run_steps(2);
            h.get_by_label("Preserve Fades when Editing").click();
            h.run_steps(2);
            assert!(!h.state().ui.preserve_fades_when_editing);
            h.get_by_label(button).click();
            h.run_steps(2);
            assert_eq!(h.state().ui.preserve_fades_when_editing, preserve);
            let prefs = serde_json::to_vec(&h.state().ui).unwrap();
            assert_eq!(serde_json::from_slice::<crate::UiState>(&prefs).unwrap().preserve_fades_when_editing, preserve);

            let s = h.state_mut().engine.session_mut();
            let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Transition"));
            let rate = s.sample_rate.hz();
            let pcm: Vec<_> = (0..1_280).map(|i| 0.25 + (i as f32 * 0.029).sin() * 0.2).collect();
            let source = soundcraft_engine::io::add_source(
                s,
                "Generated transition",
                craft_audio::AudioBuffer { sample_rate: rate, channels: vec![pcm.clone()] },
                None,
                FileFormat::Wav,
            );
            let mut clip = Clip::audio(s.new_clip_id(), "Fade", source, 128, 96, 1_024);
            clip.gain_db = -3.0;
            clip.gain_env = vec![(0, 2.0), (300, -1.0), (790, 1.0)];
            clip.fade_in = Fade { len: 768, shape: FadeShape::SCurve, curvature: 0.35 };
            clip.fade_out = Fade { len: 128, shape: FadeShape::EqualPower, curvature: 0.0 };
            soundcraft_engine::edit::place_clip(s, track, clip.clone());
            let cut = clip.start + 384;
            let app = h.state_mut();
            app.run("edit.select", json!({"tracks": [track], "start": cut, "end": cut})).unwrap();
            let before = app.engine.session_arc();
            let history = app.engine.undo_history().len();
            let original = soundcraft_mix::render_clips(&before, track, clip.range());
            crate::menus::invoke_menu(app, "edit.separate", "Edit > Separate > At Selection");
            h.run_steps(2);
            let separated = h.state().engine.session();
            let [left, right] = separated.track(track).unwrap().clips() else { panic!("expected two clip pieces") };
            assert_eq!(left.id, clip.id);
            assert_ne!(left.id, right.id);
            assert_eq!((left.start, left.end(), right.start, right.end()), (clip.start, cut, cut, clip.end()));
            assert_eq!((left.source(), right.source(), right.source_offset()), (Some(source), Some(source), 512));
            assert_eq!(right.fade_out, clip.fade_out);
            assert_eq!(separated.pool.get(source).unwrap().buffer.channels[0], pcm);
            let rendered = soundcraft_mix::render_clips(separated, track, clip.range());
            let difference = rendered[0].iter().zip(&original[0]).map(|(a, b)| (a - b).abs()).fold(0.0_f32, f32::max);
            if preserve {
                assert!(difference < 3e-5, "the original fade curve changed by {difference}");
            } else {
                assert!(difference > 0.08, "the default edit must still clear the internal fade");
            }
            assert_eq!(h.state().engine.undo_history().len(), history + 1);
            assert!(h.state_mut().engine.undo());
            assert_eq!(h.state().engine.session(), before.as_ref());
        }
    }

    #[test]
    fn back_forward_preferences_apply_the_musical_step_to_the_toolbar() {
        let mut harness = preferences_harness(egui::vec2(1600.0, 1000.0));
        {
            let app = harness.state_mut();
            app.run("event.tempo", json!({"at": 96_000, "bpm": 60})).unwrap();
            app.ui.preferences_page = PreferencesPage::Operation;
        }
        harness.run_steps(4);
        harness.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Back/Forward Time Scale").click();
        harness.run_steps(2);
        harness.get_by_label("Bars").click();
        harness.run_steps(2);
        assert_eq!(TransportStep::for_session(harness.state().engine.session()), TransportStep::Seconds(1.0));
        harness.get_by_label("OK").click();
        harness.run_steps(2);

        assert_eq!(TransportStep::for_session(harness.state().engine.session()), TransportStep::Bars(2));
        assert!(
            !harness.state().engine.session().edit.flag("transport.fast_navigation_latched"),
            "choosing the back/forward step must not turn on latched fast navigation"
        );
        harness.get_by_label("Fast Forward").click();
        harness.run_steps(2);
        assert_eq!(harness.state().engine.session().edit.playhead, 288_000);
        harness.get_by_label("Rewind").click();
        harness.run_steps(2);
        assert_eq!(harness.state().engine.session().edit.playhead, 0);
    }

    #[test]
    fn track_number_preference_counts_only_shown_tracks_when_cleared() {
        let mut h = preferences_harness(egui::vec2(1280.0, 1000.0));
        let app = h.state_mut();
        app.run("track.new", json!({"rows": [{"name": "First"}, {"name": "Middle"}, {"name": "Last"}]})).unwrap();
        app.run("track.hide", json!({"track": "Middle", "hidden": true})).unwrap();
        app.run("view.track_number", json!({"value": true})).unwrap();
        let ids: Vec<_> = app.engine.session().tracks.iter().map(|track| track.id).collect();
        let undo = app.engine.undo_history().len();
        h.run_steps(4);

        h.get_by_label(HIDDEN_TRACK_NUMBERS_LABEL).click();
        h.run_steps(2);
        assert!(h.state().ui.keep_hidden_track_numbers);
        h.get_by_label("Cancel").click();
        h.run_steps(2);
        h.get_by_label("3  Last");

        h.state_mut().ui.show_preferences = true;
        h.run_steps(4);
        h.get_by_label(HIDDEN_TRACK_NUMBERS_LABEL).click();
        h.run_steps(2);
        h.get_by_label("OK").click();
        h.run_steps(2);
        h.get_by_label("2  Last");

        let app = h.state();
        assert!(!app.ui.keep_hidden_track_numbers);
        assert_eq!(app.engine.session().tracks.iter().map(|track| track.id).collect::<Vec<_>>(), ids);
        assert_eq!(app.engine.undo_history().len(), undo);
        assert!(app.engine.session().track_by_name("Middle").unwrap().hidden);
    }

    #[test]
    fn naming_memory_locations_during_playback_follows_the_applied_preference_and_keeps_explicit_names() {
        use soundcraft_time::{TICKS_PER_QUARTER, TimeFormat};

        for (apply, enabled) in [("OK", true), ("Cancel", false)] {
            let mut h = preferences_harness(egui::vec2(1280.0, 1000.0));
            h.state_mut().ui.preferences_page = PreferencesPage::Editing;
            h.state_mut().preferences.search = "Auto-Name Memory Locations when Playing".into();
            h.run_steps(4);
            h.get_by_label("Auto-Name Memory Locations when Playing").click();
            h.run_steps(2);
            assert!(!h.state().ui.auto_name_memory_locations, "the checkbox is a draft until applied");
            h.get_by_label(apply).click();
            h.run_steps(2);
            let app = h.state_mut();
            assert_eq!(app.ui.auto_name_memory_locations, enabled);
            app.engine.session_mut().edit.main_counter = TimeFormat::BarsBeats;
            let samples = |app: &SoundApp, beats| {
                let s = app.engine.session();
                s.tempo.tick_to_samples(beats * TICKS_PER_QUARTER, s.sample_rate)
            };
            let (first, second, third) = (samples(app, 4), samples(app, 8), samples(app, 12));
            app.engine.transport.playing = true;
            for (position, params) in [(first, json!({})), (second, json!({})), (third, json!({"name": "Director cue"}))] {
                app.engine.transport.position = position;
                app.run("markers.add", params).unwrap();
            }
            let marks = &app.engine.session().markers;
            assert_eq!(marks.iter().map(|m| m.start).collect::<Vec<_>>(), [first, second, third]);
            let names = marks.iter().map(|m| m.name.as_str()).collect::<Vec<_>>();
            assert_eq!(names, if enabled { ["2| 1| 000", "3| 1| 000", "Director cue"] } else { ["Marker 1", "Marker 2", "Director cue"] });
            if enabled {
                let recorded = app.engine.journal.iter().filter(|(id, _)| id == "markers.add").map(|(_, p)| p["at"].as_i64().unwrap());
                assert_eq!(recorded.collect::<Vec<_>>(), [first, second, third]);
            }

            app.engine.transport.playing = false;
            let stopped = app.run("markers.add", json!({})).unwrap()["id"].as_u64().unwrap();
            assert_eq!(app.engine.session().marker(soundcraft_model::MarkerId(stopped)).unwrap().name, "Marker 4");
        }
    }

    #[test]
    fn marker_color_preference_uses_palette_swatches_and_keeps_explicit_colors() {
        let mut h = preferences_harness(egui::vec2(1280.0, 1000.0));
        let add_color = |app: &mut SoundApp, params| {
            let id = app.run("markers.add", params).unwrap()["id"].as_u64().unwrap();
            app.engine.session().marker(soundcraft_model::MarkerId(id)).unwrap().color
        };
        assert_eq!(add_color(h.state_mut(), json!({"at": 500})), None);
        h.state_mut().preferences.search = "Randomize Marker Color Upon Creation".into();
        h.run_steps(3);
        h.get_by_label("Randomize Marker Color Upon Creation").click();
        h.run_steps(2);
        assert!(!h.state().ui.auto_marker_color);
        h.get_by_label("OK").click();
        h.run_steps(2);

        let app = h.state_mut();
        assert!(app.ui.auto_marker_color);
        for at in [1_000, 2_000, 3_000] {
            let color = add_color(app, json!({"at": at})).unwrap();
            assert!(soundcraft_model::TRACK_COLORS.contains(&color));
        }
        let palette = [[10, 30, 70], [140, 30, 80]];
        for at in [4_000, 5_000, 6_000] {
            let color = add_color(app, json!({"at": at, "palette": palette})).unwrap();
            assert!(palette.contains(&color));
        }
        assert_eq!(add_color(app, json!({"at": 7_000, "color": [4, 8, 12], "palette": palette})), Some([4, 8, 12]));
        assert_eq!(add_color(app, json!({"at": 8_000, "color": null})), None);
        assert_eq!(add_color(app, json!({"at": 9_000, "auto_color": false})), None);
        assert_eq!(app.engine.session().markers[0].color, None);
        let before = app.engine.session_arc();
        assert!(app.run("markers.add", json!({"at": 10_000, "palette": []})).is_err());
        assert_eq!(app.engine.session(), before.as_ref());
    }

    #[test]
    fn applied_half_db_clip_gain_nudge_accumulates_and_reverses_on_linux_and_mac() {
        use egui::{Key, Modifiers, os::OperatingSystem};
        use soundcraft_model::{ChannelFormat, Clip, FileFormat, TrackKind};

        for os in [OperatingSystem::Nix, OperatingSystem::Mac] {
            let mut h = preferences_harness(egui::vec2(1280.0, 1000.0));
            h.ctx.set_os(os);
            h.state_mut().ui.preferences_page = PreferencesPage::Editing;
            h.state_mut().preferences.search = "Clip Gain Nudge Value".into();
            h.run_steps(4);
            h.get_by_value("1 dB").click();
            h.run_steps(2);
            h.get_by_label("0.5 dB").click();
            h.run_steps(2);
            assert_eq!(h.state().ui.clip_gain_nudge_db, 1.0);
            h.get_by_label("OK").click();
            h.run_steps(2);
            assert_eq!(h.state().ui.clip_gain_nudge_db, 0.5);

            let app = h.state_mut();
            let s = app.engine.session_mut();
            let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Nudge target"));
            let sample_rate = s.sample_rate.hz();
            let src = soundcraft_engine::io::add_source(
                s,
                "Generated audio",
                craft_audio::AudioBuffer { sample_rate, channels: vec![vec![0.25; 1_024]] },
                None,
                FileFormat::Wav,
            );
            let id = s.new_clip_id();
            soundcraft_engine::edit::place_clip(s, track, Clip::audio(id, "Audio", src, 0, 0, 1_024));
            app.run("edit.select", json!({"clips": [id.0]})).unwrap();
            h.step();
            let mods = Modifiers { ctrl: true, command: os != OperatingSystem::Mac, shift: true, ..Modifiers::NONE };
            let gain = |h: &Harness<SoundApp>| h.state().engine.session().find_clip(id).unwrap().1.gain_db;
            for _ in 0..3 {
                h.key_press_modifiers(mods, Key::ArrowUp);
                h.step();
            }
            assert_eq!(gain(&h), 1.5, "{os:?}");
            h.key_press_modifiers(mods, Key::ArrowDown);
            h.step();
            assert_eq!(gain(&h), 1.0, "{os:?}");
            if os == OperatingSystem::Mac {
                h.key_press_modifiers(Modifiers { command: true, mac_cmd: true, shift: true, ..Modifiers::NONE }, Key::ArrowUp);
                h.step();
                assert_eq!(gain(&h), 1.0, "Cmd is distinct from Control on macOS");
            }
            for _ in 0..2 {
                h.key_press_modifiers(mods, Key::ArrowDown);
                h.step();
            }
            assert_eq!(gain(&h), 0.0, "{os:?}");
        }
    }

    fn double_click_clip(h: &mut Harness<'_, SoundApp>, pos: egui::Pos2) {
        use egui::{Event, Modifiers, PointerButton};

        h.hover_at(pos);
        h.step();
        // The harness advances 250 ms for each queued event. Send each press and release
        // in one input frame so the two click releases are inside the 300 ms interval.
        for _ in 0..2 {
            h.input_mut().events.extend([true, false].map(|pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            }));
            h.step();
        }
    }

    #[test]
    fn audio_clip_double_click_opens_the_applied_action_for_the_clicked_clip() {
        use egui::os::OperatingSystem;
        use soundcraft_model::{ChannelFormat, Clip, FileFormat, TrackKind};

        for (os, action) in [(OperatingSystem::Nix, AudioClipDoubleClick::NameDialog), (OperatingSystem::Mac, AudioClipDoubleClick::ClipEffects)] {
            let mut h = preferences_harness(egui::vec2(1400.0, 920.0));
            h.ctx.set_os(os);
            h.state_mut().ui.preferences_page = PreferencesPage::Editing;
            h.state_mut().preferences.search = "Double-Clicking an Audio Clip Opens".into();
            h.run_steps(4);
            h.get_by_value("Select Clip").click();
            h.run_steps(2);
            h.get_by_label(action.label()).click();
            h.run_steps(2);
            assert_eq!(h.state().ui.audio_clip_double_click, AudioClipDoubleClick::Select);
            h.get_by_label("OK").click();
            h.run_steps(2);
            assert_eq!(h.state().ui.audio_clip_double_click, action);

            let app = h.state_mut();
            let s = app.engine.session_mut();
            s.edit.zoom.samples_per_px = 64.0;
            let rate = s.sample_rate.hz();
            let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Generated phrases"));
            let src = soundcraft_engine::io::add_source(
                s,
                "Generated audio",
                craft_audio::AudioBuffer { sample_rate: rate, channels: vec![vec![0.25; 16_000]] },
                None,
                FileFormat::Wav,
            );
            let first = s.new_clip_id();
            let target = s.new_clip_id();
            soundcraft_engine::edit::place_clip(s, track, Clip::audio(first, "First phrase", src, 0, 0, 8_000));
            soundcraft_engine::edit::place_clip(s, track, Clip::audio(target, "Target phrase", src, 0, 16_000, 8_000));
            app.run("edit.tool", json!({"tool": "grabber"})).unwrap();
            app.run("edit.select", json!({"clips": [first.0]})).unwrap();
            h.run_steps(3);

            let app = h.state();
            let timeline = crate::edit_window::rect(app.edit_layout.timeline);
            let row = crate::edit_window::rect(app.edit_layout.rows.iter().find(|(id, _)| *id == track.0).unwrap().1);
            let pos = egui::pos2(crate::edit_window::x_of(app.engine.session(), timeline, 20_000), row.center().y);
            double_click_clip(&mut h, pos);
            h.run_steps(2);
            let app = h.state();
            assert_eq!(app.engine.session().edit.selected_clips, [target]);
            if action == AudioClipDoubleClick::NameDialog {
                assert!(
                    matches!(&app.dialogs.open, Some(crate::dialogs::Dialog::RenameClip { id, name }) if *id == target && name == "Target phrase")
                );
                assert!(!app.ui.show_clip_effects);
            } else {
                assert!(app.ui.show_clip_effects);
                assert!(app.dialogs.open.is_none());
            }
            assert!(!app.ui.show_midi_editor);
        }
    }

    #[test]
    fn midi_clip_double_click_opens_the_same_clip_in_either_editor_host() {
        use crate::docking::Panel;
        use soundcraft_model::{ChannelFormat, Clip, TrackKind};

        const LABEL: &str = "Double-Clicking a MIDI Clip Opens";
        let mut h = preferences_harness(egui::vec2(1400.0, 920.0));
        let app = h.state_mut();
        let s = app.engine.session_mut();
        s.edit.zoom.samples_per_px = 64.0;
        let track = s.add_track(TrackKind::Midi, ChannelFormat::Mono, Some("MIDI phrase"));
        let clip = s.new_clip_id();
        soundcraft_engine::edit::place_clip(s, track, Clip::midi(clip, "Generated MIDI", 8_000, 8_000, soundcraft_midi::Sequence::default()));
        app.run("edit.tool", json!({"tool": "grabber"})).unwrap();
        for separate in [false, true, false] {
            let app = h.state_mut();
            let initial = app.ui.midi_clip_double_click_separate;
            app.ui.show_preferences = true;
            app.ui.preferences_page = PreferencesPage::Midi;
            app.preferences.search = LABEL.into();
            h.run_steps(4);
            if separate != initial {
                let (current, choice) =
                    if separate { ("Docked MIDI Editor", "Separate MIDI Editor") } else { ("Separate MIDI Editor", "Docked MIDI Editor") };
                h.get_by_value(current).click();
                h.run_steps(2);
                h.get_by_label(choice).click();
                h.run_steps(2);
            }
            assert_eq!(h.state().ui.midi_clip_double_click_separate, initial);
            h.get_by_label("OK").click();
            h.run_steps(4);
            assert_eq!(h.state().ui.midi_clip_double_click_separate, separate);

            let app = h.state();
            let timeline = crate::edit_window::rect(app.edit_layout.timeline);
            let row = crate::edit_window::rect(app.edit_layout.rows.iter().find(|(id, _)| *id == track.0).unwrap().1);
            let pos = egui::pos2(crate::edit_window::x_of(app.engine.session(), timeline, 12_000), row.center().y);
            double_click_clip(&mut h, pos);
            h.run_steps(4);

            let app = h.state();
            let layout = app.ui.docking.layout();
            assert_eq!(layout.panel_state(&Panel::Midi), craft_behavior::dock::PanelState::Front);
            assert_eq!(layout.floating.iter().any(|window| window.contains(&Panel::Midi)), separate);
            assert_eq!(app.engine.session().edit.selected_clips, [clip]);
            assert_eq!(app.midi.clip, Some(clip));
            if separate {
                h.state_mut().run("ui.dock", json!({"operation": "close", "panel": "midi"})).unwrap();
                h.run_steps(3);
            }
        }
    }

    #[test]
    fn copying_or_moving_to_a_target_playlist_reveals_its_lane_in_the_same_undo() {
        use soundcraft_model::{ChannelFormat, Clip, FileFormat, TrackKind};
        use soundcraft_time::Range;

        const LABEL: &str = "Show Target Playlists after Sending a Clip Selection";
        const TARGET_NAME: &str = "Receiving take";
        for (command, moving) in [("edit.copy_to_target_playlist", false), ("edit.move_to_target_playlist", true)] {
            let mut h = preferences_harness(egui::vec2(1400.0, 920.0));
            let app = h.state_mut();
            app.ui.preferences_page = PreferencesPage::Editing;
            app.preferences.search = LABEL.into();
            let s = app.engine.session_mut();
            let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Narration"));
            let rate = s.sample_rate.hz();
            let source = soundcraft_engine::io::add_source(
                s,
                "Generated audio",
                craft_audio::AudioBuffer { sample_rate: rate, channels: vec![vec![0.25; 8_000]] },
                None,
                FileFormat::Wav,
            );
            let clip = s.new_clip_id();
            soundcraft_engine::edit::place_clip(s, track, Clip::audio(clip, "Source take", source, 0, 8_000, 8_000));
            app.run("track.playlist_new", json!({"track": track.0, "name": TARGET_NAME})).unwrap();
            app.run("track.designate_target_playlist", json!({"track": track.0})).unwrap();
            app.run("track.playlist_select", json!({"track": track.0, "index": 0})).unwrap();
            let range = Range::new(11_000, 13_000);
            app.run("edit.select", json!({"tracks": [track.0], "start": range.start, "end": range.end})).unwrap();

            let original = app.engine.session().track(track).unwrap().clone();
            app.run(command, json!({})).unwrap();
            assert_eq!(app.engine.session().track(track).unwrap().view, original.view);
            app.run("edit.undo", json!({})).unwrap();

            h.run_steps(4);
            h.get_by_label(LABEL).click();
            h.run_steps(2);
            assert!(!h.state().ui.show_target_playlists_after_send);
            h.get_by_label("OK").click();
            h.run_steps(2);
            let target_is_painted = |h: &Harness<SoundApp>| {
                h.output().shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == TARGET_NAME))
            };
            assert!(!target_is_painted(&h));

            let app = h.state_mut();
            assert!(app.ui.show_target_playlists_after_send);
            let undo = app.engine.undo_history().len();
            app.run(command, json!({})).unwrap();
            let now = app.engine.session().track(track).unwrap();
            assert_eq!(now.view, "playlists");
            assert_eq!(now.active_playlist, original.active_playlist);
            assert_eq!(now.playlists[1].clips[0].range(), range);
            assert_eq!(now.clips().iter().any(|clip| clip.range().overlaps(&range)), !moving);
            assert_eq!(app.engine.undo_history().len(), undo + 1);
            h.run_steps(3);
            assert!(target_is_painted(&h));

            let app = h.state_mut();
            app.run("edit.undo", json!({})).unwrap();
            assert_eq!(app.engine.session().track(track).unwrap(), &original);
        }
    }

    #[test]
    fn playlist_insertion_preference_changes_order_without_changing_target_or_recent_playlists() {
        let mut h = preferences_harness(egui::vec2(1400.0, 920.0));
        let app = h.state_mut();
        let track = app.run("track.new", json!({"name": "Vocals"})).unwrap()["tracks"][0].as_u64().unwrap();
        app.run("track.playlist_new", json!({"track": track, "name": "Target take"})).unwrap();
        app.run("track.designate_target_playlist", json!({"track": track})).unwrap();
        app.run("track.playlist_new", json!({"track": track, "name": "Bottom take"})).unwrap();
        let playlist_state = |app: &SoundApp| {
            let track = app.engine.session().track(soundcraft_model::TrackId(track)).unwrap();
            let order: Vec<_> = track.playlists.iter().map(|playlist| playlist.name.clone()).collect();
            (order, track.playlists[track.active_playlist].name.clone())
        };
        let (order, active) = playlist_state(app);
        assert_eq!(order, ["Vocals", "Target take", "Bottom take"]);
        assert_eq!(active, "Bottom take");
        app.run("track.show_target_playlist", json!({"track": track})).unwrap();
        assert_eq!(playlist_state(app).1, "Target take");

        app.ui.preferences_page = PreferencesPage::Editing;
        app.preferences.search = "Add New Playlists".into();
        h.run_steps(4);
        h.get_by_value("At Bottom").click();
        h.run_steps(2);
        h.get_by_label("At Top").click();
        h.run_steps(2);
        assert!(!h.state().ui.new_playlists_at_top);
        h.get_by_label("OK").click();
        h.run_steps(2);

        let app = h.state_mut();
        assert!(app.ui.new_playlists_at_top);
        app.run("track.playlist_new", json!({"track": track, "name": "Top take"})).unwrap();
        let (order, active) = playlist_state(app);
        assert_eq!(order, ["Top take", "Vocals", "Target take", "Bottom take"]);
        assert_eq!(active, "Top take");
        app.run("track.toggle_recent_playlist", json!({"track": track})).unwrap();
        assert_eq!(playlist_state(app).1, "Bottom take");
        app.run("track.show_target_playlist", json!({"track": track})).unwrap();
        assert_eq!(playlist_state(app).1, "Target take");
    }

    #[test]
    fn new_tracks_use_tick_defaults_and_keep_explicit_samples_on_linux_and_mac() {
        use egui::{Key, Modifiers, accesskit::Role, os::OperatingSystem};

        for os in [OperatingSystem::Nix, OperatingSystem::Mac] {
            let mac = os == OperatingSystem::Mac;
            let mut h = preferences_harness(egui::vec2(1400.0, 920.0));
            h.ctx.set_os(os);
            let app = h.state_mut();
            app.run("track.new", json!({"name": "Pre-existing audio"})).unwrap();
            app.ui.preferences_page = PreferencesPage::Editing;
            app.preferences.search = "New Tracks Default to Tick Timebase".into();
            h.run_steps(4);
            h.get_by_label("New Tracks Default to Tick Timebase").click();
            h.run_steps(2);
            assert!(!h.state().ui.new_tracks_tick_timebase);
            h.get_by_label("OK").click();
            h.run_steps(2);
            assert!(h.state().ui.new_tracks_tick_timebase);
            crate::menus::invoke_menu(h.state_mut(), "track.new", "Track > New...");
            h.run_steps(3);
            let timebases = |h: &Harness<SoundApp>| {
                let Some(crate::dialogs::Dialog::NewTracks(new)) = &h.state().dialogs.open else { panic!("missing New Tracks dialog") };
                new.rows.iter().map(|row| row.timebase.clone()).collect::<Vec<_>>()
            };
            assert_eq!(timebases(&h), ["ticks"]);
            let command = Modifiers { command: true, mac_cmd: mac, ctrl: !mac, ..Modifiers::NONE };
            h.key_press_modifiers(Modifiers { shift: true, ..command }, Key::ArrowDown);
            h.run_steps(2);
            assert_eq!(timebases(&h), ["ticks", "ticks"]);
            if mac {
                h.key_press_modifiers(Modifiers { ctrl: true, alt: true, ..Modifiers::NONE }, Key::ArrowDown);
                h.step();
                assert_eq!(timebases(&h), ["ticks", "ticks"]);
            }
            h.key_press_modifiers(Modifiers { alt: true, ..command }, Key::ArrowDown);
            h.run_steps(2);
            assert_eq!(timebases(&h), ["ticks", "samples"]);
            h.get_by_role_and_label(Role::Button, "Create").click();
            h.run_steps(2);

            let app = h.state_mut();
            app.run("track.new", json!({"rows": [{"name": "API default"}, {"name": "API explicit", "timebase": "samples"}]})).unwrap();
            let tracks = &app.engine.session().tracks;
            let flags: Vec<_> = tracks.iter().map(|track| track.ticks_timebase).collect();
            assert_eq!(flags, [false, true, false, true, false], "{os:?}");
        }
    }

    /// Escape closes an open choice popup before it can cancel the complete window.
    #[test]
    fn escape_closes_a_choice_popup_before_preferences() {
        let mut harness = preferences_harness(egui::vec2(1280.0, 1000.0));
        harness.run_steps(4);
        harness.get_by_value("Dark").click();
        harness.run_steps(2);
        assert!(harness.ctx.any_popup_open());

        harness.key_press(Key::Escape);
        harness.run_steps(2);

        assert!(!harness.ctx.any_popup_open());
        assert!(harness.state().ui.show_preferences);
    }

    /// The adaptive fixed height keeps both footer buttons inside a short viewport.
    #[test]
    fn short_screens_keep_the_preferences_footer_reachable() {
        assert_eq!(preferences_window_height(1000.0), PREFERENCES_WINDOW_HEIGHT);
        assert_eq!(preferences_window_height(800.0), 776.0);

        let mut harness = preferences_harness(egui::vec2(1280.0, 800.0));
        harness.run_steps(4);
        let ok = harness.get_by_label("OK").rect();
        let cancel = harness.get_by_label("Cancel").rect();
        assert!(ok.max.y <= 800.0, "OK button is outside the screen: {ok:?}");
        assert!(cancel.max.y <= 800.0, "Cancel button is outside the screen: {cancel:?}");
    }

    /// The application menu invokes the same Preferences command as Setup.
    #[test]
    fn soundcraft_menu_opens_preferences_through_the_same_command() {
        let app = SoundApp::new(Engine::default(), None, crate::Services::default());
        let mut harness =
            Harness::builder().with_context_setup(crate::framework::install_headless).with_size(egui::vec2(1600.0, 1000.0)).build_ui_state(
                |ui, app: &mut SoundApp| {
                    app.logic(&ui.ctx().clone());
                    app.ui(ui);
                },
                app,
            );
        harness.run_steps(4);
        harness.get_by_label("SoundCraft").click();
        harness.run_steps(2);
        harness.get_by_label("Preferences...").click();
        harness.run_steps(2);
        assert!(harness.state().ui.show_preferences);
    }

    /// The in-window application menu visibly disables Preferences during playback.
    #[test]
    fn soundcraft_menu_disables_preferences_during_playback() {
        let mut app = SoundApp::new(Engine::default(), None, crate::Services::default());
        app.engine.transport.playing = true;
        let mut harness =
            Harness::builder().with_context_setup(crate::framework::install_headless).with_size(egui::vec2(1600.0, 1000.0)).build_ui_state(
                |ui, app: &mut SoundApp| {
                    app.logic(&ui.ctx().clone());
                    app.ui(ui);
                },
                app,
            );
        harness.run_steps(4);
        harness.get_by_label("SoundCraft").click();
        harness.run_steps(2);
        assert!(harness.get_by_label("Preferences...").accesskit_node().is_disabled());
    }

    /// Page declaration order remains identical to number-shortcut order.
    #[test]
    fn page_order_matches_the_platform_shortcuts() {
        assert_eq!(PreferencesPage::ALL[0], PreferencesPage::Display);
        assert_eq!(PreferencesPage::ALL[4], PreferencesPage::Metering);
        assert_eq!(PreferencesPage::ALL[8], PreferencesPage::Synchronization);
    }

    /// An empty query does not mark every page and section as a hit.
    #[test]
    fn empty_search_does_not_highlight_everything() {
        assert!(!text_matches("Display", ""));
        assert!(!text_matches("Display", "   "));
    }

    /// Page shortcuts accept only the documented primary modifier for each platform.
    #[test]
    fn page_shortcuts_require_the_platform_primary_modifier_only() {
        let command = Modifiers { command: true, ..Modifiers::NONE };
        let off_mac_control = Modifiers { command: true, ctrl: true, ..Modifiers::NONE };
        assert!(page_modifiers(command, true));
        assert!(!page_modifiers(command, false));
        assert!(page_modifiers(off_mac_control, false));
        assert!(!page_modifiers(off_mac_control, true));
    }
}
