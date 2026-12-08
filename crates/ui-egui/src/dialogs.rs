//! Modal dialogs opened by menu-style invocations.

use crate::SoundApp;
use crate::theme::{Tokens, bold};
use craft_audio::EncodeFormat;
use egui::{Align2, vec2};
use serde_json::{Value, json};
use soundcraft_engine::Engine;
use soundcraft_engine::cmd::{AacBounceRate, BounceFileReport, BouncePreset, Mp3BounceRate, NamedBounceSource, PresetRecall, supports_companion_mp3};
use soundcraft_engine::io::StripNames;
use soundcraft_engine::score::{ScoreEditorCredits, ScoreLengthUnit, ScoreOrientation, ScorePaper, ScorePaperSize, WrittenRhythmGrid};
use soundcraft_model::recording::RecordingFormat;
use soundcraft_model::{
    BeatRhythm, BeatUnit, BitDepthSetting, BusId, ClipId, GroupId, MeterClick, SEND_SLOTS, Session, SessionPosition, SourceId, TempoNotation, TrackId,
};
use soundcraft_time::Samples;
use std::sync::Arc;

mod audio_midi_extract;
mod audiosuite;
mod batch_rename;
mod batch_track_rename;
mod bounce_presets;
mod bounce_sources;
mod clip_group_gain;
mod disk_allocation;
mod duplicate_tracks;
mod elastic_properties;
mod elastic_timing;
mod external_midi_monitor;
mod fades;
mod field_recorder;
mod field_recorder_expand;
mod field_recorder_takes;
pub use fades::FadePreset;
mod adm_export;
mod adm_import;
#[cfg(not(target_arch = "wasm32"))]
mod collaboration_panel;
mod files;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod group_key_tests;
mod group_link_presets;
mod import_presets;
mod marker_numbering;
mod midi_patch;
mod midi_program;
mod midi_studio;
mod missing_audio;
mod recording_recovery;
mod score_handoff;
#[cfg(not(target_arch = "wasm32"))]
mod score_print;
mod session_credits;
mod session_import_matches;
pub(crate) mod session_import_profiles;
pub(crate) mod session_templates;
mod session_text;
mod shared_project_checkpoints;
mod shared_project_transfer;
mod shared_project_versions;
pub(crate) mod shared_projects;
mod source_properties;
mod strip_silence;

#[cfg(test)]
use audiosuite::SPEED_RAMP_CHOICES;
use audiosuite::audiosuite_window;
pub(crate) use audiosuite::{audiosuite_window_id, hosted_effect_menu, offline_preset_command};
pub use files::{NotUnicode, ask_to_save, open_path, open_session_bytes, run_or_ask, takes_path, unicode};
use files::{OPEN_PENDING, default_dir, open_pending_session, path_dialog};
pub use group_link_presets::GroupLinkPreset;
pub use midi_studio::StudioDraft;
pub use session_credits::CreditsDraft;
pub use session_import_matches::MatchDraft;
pub use session_import_profiles::SessionImportAttribute;
use strip_silence::{AUTO_NAME_LABELS, STRIP_NAME_LABELS, StripRectangles, StripValues, auto_rename_action, strip_name_fields, strip_silence_action};
pub use strip_silence::{StripRects, strip_silence_rectangles};

pub mod new_tracks;
pub mod ops_windows;
pub(super) mod recent;
pub mod recovery;
pub mod spot;

fn meter_change_dialog(s: &Session, at: Samples) -> Dialog {
    let tick = s.tempo.samples_to_ticks(at, s.sample_rate);
    let meter = s.tempo.meter_at_tick(tick);
    let exact = tick == meter.tick && tick > 0 && {
        let previous = s.tempo.meter_at_tick(tick - 1);
        (tick - previous.tick).rem_euclid(previous.ticks_per_bar()) != 0
    };
    Dialog::MeterChange { at, numerator: meter.numerator, denominator: meter.denominator, exact, click_unit: s.meter_click_unit(meter.tick) }
}

fn beat_anchor_dialog(s: &Session, at: Samples) -> Dialog {
    let at = at.max(0);
    let position = s.tempo.bar_beat_at(at, s.sample_rate);
    Dialog::BeatAnchor { at, bar: position.bar.saturating_add(s.bar_number_offset()), beat: position.beat, tick: 0 }
}

const KEY_TONICS: &[&str] = &["C", "C#", "Db", "D", "D#", "Eb", "E", "F", "F#", "Gb", "G", "G#", "Ab", "A", "A#", "Bb", "B"];

fn key_change_dialog(s: &Session, at: Samples) -> Dialog {
    let (tonic, mode) = s
        .key_signatures
        .iter()
        .filter(|(marker, _)| *marker <= at)
        .max_by_key(|(marker, _)| *marker)
        .and_then(|(_, key)| key.split_once(' '))
        .filter(|(tonic, _)| KEY_TONICS.contains(tonic))
        .unwrap_or(("C", "major"));
    Dialog::KeyChange { at, tonic: tonic.into(), minor: mode == "minor", pitch_edit: KeyPitchEdit::None }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyPitchEdit {
    None,
    Transpose,
    Constrain,
}

#[derive(Debug, Clone)]
pub enum Dialog {
    NewTracks(new_tracks::NewTracks),
    MidiPatch(midi_patch::MidiPatchPicker),
    MidiProgram(midi_program::MidiProgramForm),
    ScoreHandoff(score_handoff::ScoreHandoff),
    ExternalMidiMonitor(external_midi_monitor::ExternalMidiMonitorForm),
    SharedProjects(shared_projects::SharedProjects),
    SharedProjectCheckpoints(shared_project_checkpoints::SharedProjectCheckpoints),
    SharedProjectTransfer(shared_project_transfer::SharedProjectTransfer),
    SharedProjectVersions(shared_project_versions::SharedProjectVersions),
    DuplicateTracks(duplicate_tracks::DuplicateTracks),
    DeleteFolderTracks(Vec<TrackId>),
    BatchRename(batch_rename::BatchRename),
    ClipGroupGain(clip_group_gain::GroupGain),
    NumberMarkers(marker_numbering::NumberMarkers),
    BatchTrackRename(batch_track_rename::BatchTrackRename),
    SessionLauncher,
    NewSession {
        name: String,
        sample_rate: u32,
        bit_depth: BitDepthSetting,
        recording_format: RecordingFormat,
        split_mono: bool,
        demo: bool,
        location: String,
        template_path: String,
        template_category: Option<String>,
        io_profile: String,
    },
    SaveSessionTemplate {
        path: String,
        category: String,
        include_media: bool,
    },
    SaveSessionCopy {
        path: String,
        selected_range: bool,
        active_playlists_only: bool,
        compact_audio: bool,
        compact_handles_ms: f64,
        omit_elastic_renders: bool,
        include_picture: bool,
        preserve_folders: bool,
        convert_audio: bool,
        audio_format: EncodeFormat,
        sample_rate: Option<u32>,
        bit_depth: BitDepthSetting,
        dither: bool,
    },
    SessionText(session_text::SessionTextDialog),
    SessionCredits(CreditsDraft),
    MidiStudio(StudioDraft),
    RecoveredMedia {
        path: String,
        rows: Vec<(String, String, bool)>,
        missing_plugins: Vec<soundcraft_engine::io::MissingPlugin>,
    },
    MissingPlugins {
        plugins: Vec<soundcraft_engine::io::MissingPlugin>,
        path: String,
    },
    MissingAudioFinder(Box<missing_audio::MissingAudioFinder>),
    RelinkAudio {
        source: SourceId,
        location: String,
        substitute: bool,
    },
    DiskAllocation(disk_allocation::DiskAllocation),
    RecoverRecording(recording_recovery::RecordingRecovery),
    AdmImport(adm_import::AdmImport),
    AdmExport {
        cmd: String,
        path: String,
        options: adm_export::AdmExport,
    },
    ImportSessionData {
        path: String,
        mode: SessionImportMode,
        overlay_playlists: bool,
        preserve_track_folders: bool,
        attributes: SessionImportAttributes,
        link_media: bool,
        placement: SessionImportPlacement,
        destination_timecode: String,
        source_track: String,
        destination_track: Option<TrackId>,
        marker_rulers: [bool; 5],
        marker_offset: String,
        match_tracks: MatchDraft,
    },
    TrackBounce {
        track: TrackId,
        path: String,
        include_mix_controls: bool,
    },
    Bounce {
        path: String,
        default_folder: String,
        source: Option<BusId>,
        named_sources: Vec<NamedBounceSource>,
        interleave_stems: bool,
        format: EncodeFormat,
        aac_rate: AacBounceRate,
        mp3_rate: Mp3BounceRate,
        bit_depth: String,
        sample_rate: Option<u32>,
        preset_name: String,
        sum_mono: bool,
        pad_to_frame: bool,
        import_back: bool,
        normalize: bool,
        realtime: bool,
        dither: bool,
        companion_mp3: bool,
    },
    BounceResults(Vec<BounceFileReport>),
    BounceMovie {
        path: String,
        picture: bool,
        source_picture: bool,
        burn_timecode: bool,
        picture_codec: soundcraft_engine::io::MoviePictureCodec,
        picture_bitrate: Option<u32>,
        color_space: soundcraft_engine::io::MovieColorSpace,
        timecode: bool,
        audio: soundcraft_engine::io::MovieAudioCodec,
        sources: Vec<Option<BusId>>,
    },
    ExportClips {
        path: String,
        format: EncodeFormat,
        sample_rate: Option<u32>,
        precision: ClipExportPrecision,
    },
    RenameTrack {
        id: TrackId,
        name: String,
    },
    RenameBus {
        id: BusId,
        name: String,
    },
    EditAlternatePlaylist {
        track: TrackId,
        index: usize,
        original: String,
        rename: Option<String>,
    },
    RenameClip {
        id: ClipId,
        name: String,
    },
    CaptureClip {
        name: String,
    },
    RenameMarker {
        id: soundcraft_model::MarkerId,
        name: String,
    },
    ClearClips {
        clips: Vec<ClipId>,
        sources: Vec<SourceId>,
        message: String,
    },
    // Clip › Unloop…: the clips `clip.unloop` would take when it opened.
    Unloop {
        clips: Vec<ClipId>,
    },
    PathPrompt {
        cmd: String,
        title: String,
        path: String,
        key: String,
    },
    ImportCdTrack {
        path: String,
        number: u8,
    },
    ImportSlicedWave {
        command: &'static str,
        path: String,
        source_bpm: Option<f64>,
    },
    ImportMidi {
        path: String,
        split_channels: bool,
        track_kind: &'static str,
        tempo_map: bool,
        key_signatures: bool,
        markers: bool,
    },
    ImportVideo(ImportVideoForm),
    ExportMidi {
        title: String,
        path: String,
        single_track: bool,
    },
    ExportAaf {
        title: String,
        path: String,
        render_fades: bool,
        embedded: bool,
        align_to_frames: bool,
    },
    Number {
        cmd: String,
        title: String,
        key: String,
        value: f64,
        suffix: String,
    },
    TempoChange {
        at: Samples,
        bpm: f64,
        unit: BeatUnit,
    }, // from double-clicking the tempo ruler
    TempoStretch {
        ticks: Vec<i64>,
        seconds: f64,
    },
    MeterChange {
        at: Samples,
        numerator: u32,
        denominator: u32,
        exact: bool,
        click_unit: Option<BeatUnit>,
    },
    RenumberBars {
        at: Samples,
        bar: i64,
    },
    BeatAnchor {
        at: Samples,
        bar: i64,
        beat: i64,
        tick: i64,
    },
    MoveBeatAnchor {
        at: Samples,
        tick: i64,
    },
    KeyChange {
        at: Samples,
        tonic: String,
        minor: bool,
        pitch_edit: KeyPitchEdit,
    },
    TrackPreset {
        track: TrackId,
        path: String,
        tags: String,
        include_members: Option<bool>,
        recall: PresetRecall,
    },
    SourceProperties(source_properties::SourceProperties),
    ElasticProperties(elastic_properties::ElasticProperties),
    AudioMidiExtraction(audio_midi_extract::AudioMidiExtraction),
    FieldRecorderMatch(field_recorder::FieldRecorderMatch),
    FieldRecorderExpansion(field_recorder_expand::FieldRecorderExpansion),
    FieldRecorderTakes(field_recorder_takes::FieldRecorderTakes),
    DisableElastic(TrackId),
    ImportPresets(import_presets::ImportPresets),
    PresetReceiver {
        source: TrackId,
        path: String,
    },
    RecallPresetComponent {
        track: TrackId,
        path: String,
        component: PresetComponent,
    },
    InputQuantize {
        enabled: bool,
        grid: i64,
        strength: f64,
        swing: f64,
    },
    Quantize {
        strength: f64,
        releases: bool,
        random: u8,
    },
    Spot(crate::spot::Spot),
    Fades {
        shape: String,
        adjust_existing_shape: bool,
        preset_name: String,
    },
    CopyToSends(CopyToSends),
    CreateSendReturn {
        track: TrackId,
        slot: usize,
        name: String,
        mono: bool,
    },
    StripSilence {
        threshold: f64,
        min_ms: f64,
        pre_ms: f64,
        post_ms: f64,
    },
    // Strip Silence › Rename: `strip` holds the Strip Silence values to return to.
    StripSilenceRename {
        strip: [f64; 4],
        names: StripNames,
    },
    // Clip List › Auto Rename: the names that editing gives the clips it separates from `clips`.
    AutoRename {
        clips: Vec<ClipId>,
        names: StripNames,
    },
    // `id: None` creates (Track › Group…); `id: Some` modifies that group (Groups list › Modify Group…).
    Group {
        id: Option<GroupId>,
        name: String,
        key: String,
        edit: bool,
        mix: bool,
        playlists: bool,
        follow_shared: bool,
        preset_name: String,
        links: GroupLinkPreset,
        members: Vec<(u64, String, bool)>,
    },
    SharedGroupLinks(GroupLinkPreset),
    Session {
        frame_rate: String,
        feet_frames_rate: Option<soundcraft_model::FeetFramesRate>,
        bit_depth: String,
        recording_format: RecordingFormat,
        split_mono: bool,
        pan_depth_db: Option<f64>,
        meter_timing: soundcraft_model::meter_timing::MeterTiming,
    },
    // Clip › Loop…: `length` is typed in `format`, measured from `start` (the first selected clip's).
    // `filled` is the text the field opened with and the exact length it stands for.
    Loop {
        by: LoopBy,
        count: u32,
        length: String,
        format: soundcraft_time::TimeFormat,
        start: Samples,
        filled: (String, Samples),
        crossfade: Option<LoopFadeDialog>,
    },
    #[cfg(not(target_arch = "wasm32"))]
    ScorePrint(Box<score_print::ScorePrint>),
    ScoreSetup {
        title: String,
        composer: String,
        bars_per_system: u32,
        show_track_names: bool,
        credits: ScoreEditorCredits,
        paper: ScorePaper,
        display_grid: WrittenRhythmGrid,
    },
    SaveChanges {
        then: (String, Value),
    },
}

#[derive(Debug, Clone)]
pub struct CopyToSends {
    tracks: Vec<u64>,
    available: [bool; SEND_SLOTS],
    pan_compatible: [bool; SEND_SLOTS],
    sends: [bool; SEND_SLOTS],
    properties: [bool; 3],
    envelopes: bool,
}

/// The Clip Looping dialog's choice of how far a clip is looped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoopBy {
    /// Number of Loops.
    Count,
    /// Loop Length.
    Length,
    /// Loop Until End of Session or Next Clip.
    Fill,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionImportMode {
    NewTracks,
    ExistingTrack,
    AutomationRange,
    MarkerRulers,
    MatchTracks,
}

impl SessionImportMode {
    fn label(self) -> &'static str {
        match self {
            Self::NewTracks => "Add new tracks",
            Self::ExistingTrack => "Import into an existing track",
            Self::AutomationRange => "Import only the saved automation range",
            Self::MarkerRulers => "Import marker rulers",
            Self::MatchTracks => "Match existing tracks by name",
        }
    }
}

#[derive(Debug, Clone)]
pub struct SessionImportAttributes {
    custom: bool,
    clips: bool,
    comments: bool,
    inserts: bool,
    profile_name: String,
}

impl Default for SessionImportAttributes {
    fn default() -> Self {
        Self { custom: false, clips: true, comments: false, inserts: false, profile_name: String::new() }
    }
}

impl SessionImportAttributes {
    fn selected(&self) -> Option<Vec<SessionImportAttribute>> {
        use SessionImportAttribute::{Clips, Comments, Inserts};

        self.custom.then(|| {
            [(self.clips, Clips), (self.comments, Comments), (self.inserts, Inserts)]
                .into_iter()
                .filter_map(|(on, name)| on.then_some(name))
                .collect()
        })
    }

    fn show(&mut self, app: &mut SoundApp, ui: &mut egui::Ui) {
        use SessionImportAttribute::{Clips, Comments, Inserts};

        if let Some(attributes) = session_import_profiles::choose(app, ui, &mut self.profile_name) {
            self.custom = true;
            self.clips = attributes.contains(&Clips);
            self.comments = attributes.contains(&Comments);
            self.inserts = attributes.contains(&Inserts);
        }
        crate::widgets::checkbox(ui, &mut self.custom, crate::localization::text("Choose track attributes"));
        if self.custom {
            ui.horizontal_wrapped(|ui| {
                crate::widgets::checkbox(ui, &mut self.clips, crate::localization::text("Clips and playlists"));
                crate::widgets::checkbox(ui, &mut self.comments, crate::localization::text("Track comments"));
                crate::widgets::checkbox(ui, &mut self.inserts, crate::localization::text("Insert chain"));
            });
        }
        if let Some(attributes) = self.selected() {
            session_import_profiles::save_control(app, ui, &mut self.profile_name, &attributes);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionImportPlacement {
    Relative,
    Absolute,
    Specified,
}

impl SessionImportPlacement {
    fn label(self) -> &'static str {
        match self {
            Self::Relative => "Relative to the session start",
            Self::Absolute => "Match absolute timecode",
            Self::Specified => "Place at a specified timecode",
        }
    }
}

/// Which part of an existing track to replace from a preset.
#[derive(Debug, Clone, Copy)]
pub enum PresetComponent {
    Inserts,
    Sends,
}

#[derive(Default)]
pub struct Dialogs {
    pub open: Option<Dialog>,
    preserve_native_audio: bool,
    recover_media_names: bool,
    protect_session_writer: bool,
    recovery_folder: String,
    convert_import_bit_depth: bool,
    reinterpret_import_rate: bool,
    audio_resample_quality: soundcraft_engine::io::ResampleQuality,
    reference_clip_group_media: bool,
    clip_group_list_only: bool,
    adopt_loop_tempo: bool,
    conform_loop_tempo: bool,
    /// Runs once the session has been saved from `SaveChanges`.
    after_save: Option<(String, Value)>,
    /// A session the browser read while the open one had changes, waiting for `SaveChanges`.
    pending_session: Option<(String, Vec<u8>)>,
    /// The naming scheme Strip Silence gives the clips it leaves, kept from one use to the next.
    pub strip_names: StripNames,
    /// The values Strip Silence last had, which it opens with next time.
    strip_values: StripValues,
    /// The Strip Silence rectangles the Edit window draws while Strip Silence is open.
    strip_rectangles: StripRectangles,
    fade_audition: bool,
    /// True while a dialog was drawn on the previous frame.
    shown: bool,
}

impl Dialogs {
    pub(crate) fn open_missing_audio_finder(&mut self, e: &Engine, source: Option<SourceId>) {
        let location = e.session().folder.as_ref().map_or_else(default_dir, |folder| folder.to_string_lossy().into_owned());
        self.set(Dialog::MissingAudioFinder(Box::new(missing_audio::MissingAudioFinder::new(source, location))));
    }

    pub(crate) fn open_field_recorder_match(&mut self, engine: &Engine, clip: ClipId) {
        self.set(Dialog::FieldRecorderMatch(field_recorder::FieldRecorderMatch::new(engine, clip)));
    }

    pub(crate) fn open_relink_audio(&mut self, e: &Engine, source: SourceId) -> bool {
        if !soundcraft_engine::io::has_audio_identity(e.session(), source) {
            return false;
        }
        if !e.session().pool.contains(source) {
            self.open_missing_audio_finder(e, Some(source));
            return true;
        }
        let location = e.session().folder.as_ref().map_or_else(default_dir, |folder| folder.join("Audio Files").to_string_lossy().into_owned());
        self.set(Dialog::RelinkAudio { source, location, substitute: false });
        true
    }

    pub(crate) fn open_audio_substitute(&mut self, e: &Engine, source: SourceId) -> bool {
        if !soundcraft_engine::io::can_substitute_audio(e.session(), source) {
            return false;
        }
        let location = e.session().folder.as_ref().map_or_else(default_dir, |folder| folder.to_string_lossy().into_owned());
        self.set(Dialog::RelinkAudio { source, location, substitute: true });
        true
    }

    pub(crate) fn open_missing_plugins(&mut self, e: &Engine, plugins: Vec<soundcraft_engine::io::MissingPlugin>) {
        let name = soundcraft_engine::io::sanitize_name(&e.session().name);
        let filename = format!("{name} Missing Plugins.json");
        let folder = e.path.as_deref().and_then(|path| std::path::Path::new(path).parent()).unwrap_or_else(|| std::path::Path::new(""));
        self.set(Dialog::MissingPlugins { plugins, path: folder.join(filename).to_string_lossy().into_owned() });
    }

    pub(crate) fn open_score_handoff(&mut self, engine: &Engine, application: Option<std::path::PathBuf>) {
        self.set(Dialog::ScoreHandoff(score_handoff::ScoreHandoff::new(engine, application)));
    }

    /// Returns the stable UI identifier of the currently open dialog.
    pub fn open_name(&self) -> Option<&'static str> {
        self.open.as_ref().map(|d| match d {
            Dialog::NewTracks(_) => "new_tracks",
            Dialog::MidiPatch(_) => "midi_patch_names",
            Dialog::MidiProgram(_) => "midi_program_output",
            Dialog::ScoreHandoff(_) => "score_handoff",
            Dialog::ExternalMidiMonitor(_) => "external_midi_monitor",
            Dialog::SharedProjects(_) => "shared_projects",
            Dialog::SharedProjectCheckpoints(_) => "shared_project_checkpoints",
            Dialog::SharedProjectTransfer(transfer) => transfer.dialog_name(),
            Dialog::SharedProjectVersions(_) => "shared_project_versions",
            Dialog::DuplicateTracks(_) => "duplicate_tracks",
            Dialog::DeleteFolderTracks(_) => "delete_folder_tracks",
            Dialog::SessionLauncher => "session_launcher",
            Dialog::NewSession { .. } => "new_session",
            Dialog::SaveSessionTemplate { .. } => "save_session_template",
            Dialog::SaveSessionCopy { .. } => "save_session_copy",
            Dialog::SessionText(_) => "export_session_text",
            Dialog::SessionCredits(_) => "session_credits",
            Dialog::MidiStudio(_) => "midi_studio",
            Dialog::MissingPlugins { .. } => "missing_plugins",
            Dialog::RecoveredMedia { .. } => "recovered_media",
            Dialog::RelinkAudio { .. } => "relink_audio",
            Dialog::MissingAudioFinder(_) => "missing_audio_finder",
            Dialog::DiskAllocation(_) => "disk_allocation",
            Dialog::RecoverRecording(_) => "recover_recording",
            Dialog::AdmImport(_) => "adm_import",
            Dialog::AdmExport { .. } => "adm_export",
            Dialog::ImportSessionData { .. } => "import_session_data",
            Dialog::Bounce { .. } => "bounce",
            Dialog::BounceResults(_) => "bounce_results",
            Dialog::BounceMovie { .. } => "bounce_movie",
            Dialog::ExportClips { .. } => "export_clips",
            Dialog::RenameTrack { .. } => "rename_track",
            Dialog::RenameBus { .. } => "rename_bus",
            Dialog::EditAlternatePlaylist { rename: Some(_), .. } => "rename_alternate_playlist",
            Dialog::EditAlternatePlaylist { rename: None, .. } => "delete_alternate_playlist",
            Dialog::RenameClip { .. } => "rename_clip",
            Dialog::CaptureClip { .. } => "capture_clip",
            Dialog::BatchRename(_) => "batch_rename_clips",
            Dialog::ClipGroupGain(_) => "clip_group_gain",
            Dialog::NumberMarkers(_) => "number_markers",
            Dialog::BatchTrackRename(_) => "batch_rename_tracks",
            Dialog::RenameMarker { .. } => "rename_marker",
            Dialog::ClearClips { .. } => "clear_clips",
            Dialog::Unloop { .. } => "unloop",
            Dialog::SourceProperties(_) => "source_properties",
            Dialog::ElasticProperties(_) => "elastic_properties",
            Dialog::AudioMidiExtraction(_) => "audio_midi_extract",
            Dialog::TrackBounce { .. } => "track_bounce",
            Dialog::PathPrompt { .. } | Dialog::ImportMidi { .. } | Dialog::ExportAaf { .. } | Dialog::ExportMidi { .. } => "path",
            Dialog::ImportCdTrack { .. } => "import_cd_track",
            Dialog::ImportSlicedWave { .. } => "import_sliced_wave",
            Dialog::ImportVideo(_) => "import_video",
            Dialog::FieldRecorderMatch(_) => "field_recorder_match",
            Dialog::FieldRecorderExpansion(_) => "field_recorder_expand",
            Dialog::FieldRecorderTakes(_) => "field_recorder_takes",
            Dialog::DisableElastic(_) => "disable_elastic",
            Dialog::TrackPreset { include_members: Some(_), .. } => "folder_preset",
            Dialog::TrackPreset { .. } => "track_preset",
            Dialog::ImportPresets(_) => "import_presets",
            Dialog::PresetReceiver { .. } => "preset_receiver",
            Dialog::RecallPresetComponent { component: PresetComponent::Inserts, .. } => "recall_preset_inserts",
            Dialog::RecallPresetComponent { component: PresetComponent::Sends, .. } => "recall_preset_sends",
            Dialog::Number { .. } | Dialog::Quantize { .. } => "number",
            Dialog::InputQuantize { .. } => "input_quantize",
            Dialog::TempoChange { .. } => "tempo_change",
            Dialog::TempoStretch { .. } => "tempo_stretch",
            Dialog::MeterChange { .. } => "meter_change",
            Dialog::RenumberBars { .. } => "renumber_bars",
            Dialog::BeatAnchor { .. } => "beat_anchor",
            Dialog::MoveBeatAnchor { .. } => "move_beat_anchor",
            Dialog::KeyChange { .. } => "key_change",
            Dialog::Spot(_) => "spot",
            Dialog::Fades { .. } => "fades",
            Dialog::CopyToSends(_) => "copy_to_sends",
            Dialog::CreateSendReturn { .. } => "create_send_return",
            Dialog::StripSilence { .. } => "strip_silence",
            Dialog::StripSilenceRename { .. } => "strip_silence_rename",
            Dialog::AutoRename { .. } => "auto_rename",
            Dialog::Group { id: None, .. } => "group",
            Dialog::Group { id: Some(_), .. } => "modify_group",
            Dialog::SharedGroupLinks(_) => "shared_group_links",
            Dialog::Session { .. } => "session",
            Dialog::Loop { .. } => "clip_looping",
            #[cfg(not(target_arch = "wasm32"))]
            Dialog::ScorePrint(_) => "score_print",
            Dialog::ScoreSetup { .. } => "score_setup",
            Dialog::SaveChanges { .. } => "save_changes",
        })
    }

    /// Whether a worker thread is finding Strip Silence rectangles.
    pub fn strip_scan_running(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.strip_rectangles.running.is_some()
        }
        #[cfg(target_arch = "wasm32")]
        {
            false
        }
    }

    /// The open session was replaced: closes a dialog that holds track, clip, source, marker or group ids, since the new
    /// session can reuse those ids for other objects.
    pub(crate) fn session_replaced(&mut self) {
        if matches!(
            self.open,
            Some(
                Dialog::RenameTrack { .. }
                    | Dialog::RenameClip { .. }
                    | Dialog::RenameMarker { .. }
                    | Dialog::ClearClips { .. }
                    | Dialog::Unloop { .. }
                    | Dialog::AutoRename { .. }
                    | Dialog::Spot(_)
                    | Dialog::Group { .. }
                    | Dialog::SessionLauncher
                    | Dialog::SessionCredits(_)
                    | Dialog::RecoverRecording(_)
                    | Dialog::MissingAudioFinder(_)
            )
        ) {
            self.open = None;
        }
    }

    pub fn open_rename_track(&mut self, id: TrackId, name: &str) {
        self.set(Dialog::RenameTrack { id, name: name.to_string() });
    }

    pub(crate) fn open_rename_bus(&mut self, id: BusId, name: &str) {
        self.set(Dialog::RenameBus { id, name: name.into() });
    }

    pub(crate) fn open_edit_alternate_playlist(&mut self, track: TrackId, index: usize, name: &str, rename: bool) {
        self.set(Dialog::EditAlternatePlaylist { track, index, original: name.to_owned(), rename: rename.then(|| name.to_owned()) });
    }

    pub(crate) fn open_source_properties(&mut self, engine: &Engine, ctx: &egui::Context, id: SourceId, clip: Option<ClipId>) {
        if let Some(properties) = source_properties::SourceProperties::open(engine, ctx, id, clip) {
            self.set(Dialog::SourceProperties(properties));
        }
    }

    pub(crate) fn open_duplicate_tracks(&mut self, tracks: Vec<TrackId>) {
        self.set(Dialog::DuplicateTracks(duplicate_tracks::DuplicateTracks::new(tracks)));
    }

    pub(crate) fn open_delete_folder_tracks(&mut self, s: &Session, tracks: Vec<TrackId>) -> bool {
        let has_members = s.tracks.iter().any(|track| track.folder.is_some_and(|parent| tracks.contains(&parent)));
        if has_members {
            self.set(Dialog::DeleteFolderTracks(tracks));
        }
        has_members
    }

    pub(crate) fn open_preset_receiver(&mut self, source: TrackId) {
        self.set(Dialog::PresetReceiver { source, path: format!("{}/", default_dir()) });
    }

    pub(crate) fn open_recall_preset_inserts(&mut self, track: TrackId) {
        self.set(Dialog::RecallPresetComponent { track, path: format!("{}/", default_dir()), component: PresetComponent::Inserts });
    }

    pub(crate) fn open_recall_preset_sends(&mut self, track: TrackId) {
        self.set(Dialog::RecallPresetComponent { track, path: format!("{}/", default_dir()), component: PresetComponent::Sends });
    }

    pub fn open_rename_clip(&mut self, id: ClipId, name: &str) {
        self.set(Dialog::RenameClip { id, name: name.to_string() });
    }

    pub(crate) fn open_batch_rename(&mut self, engine: &Engine, mut clips: Vec<ClipId>) -> bool {
        clips.retain(|id| engine.session().find_clip(*id).is_some_and(|(_, clip)| clip.is_audio()));
        if clips.is_empty() {
            return false;
        }
        self.set(Dialog::BatchRename(batch_rename::BatchRename::new(clips)));
        true
    }

    pub(crate) fn open_marker_numbering(&mut self, ids: Vec<soundcraft_model::MarkerId>) {
        self.set(Dialog::NumberMarkers(marker_numbering::NumberMarkers::new(ids)));
    }

    pub fn open_rename_marker(&mut self, id: soundcraft_model::MarkerId, name: &str) {
        self.set(Dialog::RenameMarker { id, name: name.to_string() });
    }

    /// Groups list › Modify Group…: the creation dialog, pre-filled from an existing group. False
    /// when the group is gone (deleted between the click and the menu).
    pub fn open_modify_group(&mut self, e: &Engine, id: GroupId) -> bool {
        let s = e.session();
        let Some(g) = s.group(id) else { return false };
        let members = s.tracks.iter().map(|t| (t.id.0, t.name.clone(), g.members.contains(&t.id))).collect();
        let playlists = g.attributes.iter().any(|attribute| attribute == soundcraft_model::GROUP_PLAYLIST_ATTRIBUTE);
        self.set(Dialog::Group {
            id: Some(id),
            name: g.name.clone(),
            key: soundcraft_engine::group_keys::GroupKey::of(g).to_string(),
            edit: g.edit,
            mix: g.mix,
            playlists,
            follow_shared: soundcraft_engine::group_links::follows_shared(g),
            preset_name: String::new(),
            links: GroupLinkPreset::from_attributes(&g.attributes),
            members,
        });
        true
    }

    /// Clip List › Clear: confirm before clips and files leave the session. False when there is nothing to clear.
    pub fn open_clear(&mut self, e: &Engine, clips: Vec<ClipId>, sources: Vec<SourceId>) -> bool {
        let Some(message) = clear_message(e.session(), &clips, &sources) else { return false };
        self.set(Dialog::ClearClips { clips, sources, message });
        true
    }

    /// Opens `d` in place of any open dialog. Its first frame clears the keyboard focus and ignores Enter, as for a
    /// dialog opened when none was open.
    pub(crate) fn set(&mut self, d: Dialog) {
        self.open = Some(d);
        self.shown = false;
    }

    pub(crate) fn open_recording_recovery(
        &mut self,
        document: u64,
        failures: Vec<soundcraft_engine::io::UnavailableRecordingTarget>,
        directory: Option<std::path::PathBuf>,
    ) {
        self.set(Dialog::RecoverRecording(recording_recovery::RecordingRecovery::new(document, failures, directory)));
    }

    /// Clip List › Auto Rename: the clips' naming scheme, filled in from the first clip's. False
    /// when none of the clips is in the session.
    pub fn open_auto_rename(&mut self, e: &Engine, clips: Vec<ClipId>) -> bool {
        let s = e.session();
        let Some((_, first)) = clips.iter().find_map(|id| s.find_clip(*id)) else { return false };
        let names = first.auto_name.and_then(|k| s.auto_names.get(&k)).map_or_else(StripNames::default, StripNames::from);
        self.set(Dialog::AutoRename { clips, names });
        true
    }

    pub fn open_tempo_change(&mut self, s: &Session, at: Samples) {
        let tick = s.tempo.samples_to_ticks(at, s.sample_rate);
        let event_tick = s.tempo.tempos().iter().rev().find(|event| event.tick <= tick).map_or(0, |event| event.tick);
        let unit = s.tempo_unit(event_tick);
        let bpm = s.tempo.tempo_at_tick(tick) / unit.quarter_ratio();
        self.set(Dialog::TempoChange { at, bpm, unit });
    }

    pub fn open_beat_anchor(&mut self, s: &Session, at: Samples) {
        self.set(beat_anchor_dialog(s, at));
    }

    pub fn open_key_change(&mut self, s: &Session, at: Samples) {
        self.set(key_change_dialog(s, at));
    }

    pub fn open_meter_change(&mut self, s: &Session, at: Samples) {
        self.set(meter_change_dialog(s, at));
    }

    pub(crate) fn open_disable_elastic(&mut self, track: TrackId) {
        self.open = Some(Dialog::DisableElastic(track));
    }

    pub(crate) fn open_bounce(&mut self, e: &Engine, source: Option<BusId>) {
        self.after_save = None;
        let path = bounce_dialog_path(e, "wav");
        self.set(Dialog::Bounce {
            path,
            default_folder: soundcraft_engine::cmd::bounce_folder(e.session()).unwrap_or_default(),
            source,
            named_sources: Vec::new(),
            interleave_stems: false,
            format: EncodeFormat::Wav,
            aac_rate: AacBounceRate::default(),
            mp3_rate: Mp3BounceRate::default(),
            bit_depth: "24".into(),
            sample_rate: None,
            preset_name: String::new(),
            sum_mono: false,
            pad_to_frame: false,
            import_back: false,
            normalize: false,
            realtime: false,
            dither: false,
            companion_mp3: false,
        });
    }

    /// Open the dialog for a command; false when the command has no dialog.
    pub fn open_for_command(&mut self, e: &Engine, id: &str) -> bool {
        // Unloop with no looped clip opens nothing, so it leaves a pending Save-then-continue action in place.
        let unloop_clips = if id == "clip.unloop" { soundcraft_engine::cmd::clip_ids_param(e, &json!({})) } else { Vec::new() };
        if id == "clip.unloop" && !unloop_clips.iter().any(|&c| soundcraft_engine::cmd::is_looped(e.session(), c)) {
            return false;
        }
        if id == "file.bounce_mix" {
            self.open_bounce(e, None);
            return true;
        }
        self.after_save = None;
        if id == "session.open" {
            self.recover_media_names = false;
            self.protect_session_writer = false;
            self.recovery_folder.clear();
        }
        if id == "file.import_audio" {
            self.preserve_native_audio = false;
            self.convert_import_bit_depth = false;
            self.reinterpret_import_rate = false;
            self.audio_resample_quality = Default::default();
            self.adopt_loop_tempo = false;
            self.conform_loop_tempo = false;
        }
        if id == "file.import_clip_groups" {
            self.clip_group_list_only = false;
        }
        if id == "file.export_clip_groups" {
            self.reference_clip_group_media = false;
        }
        let home = default_dir();
        let name = e.session().name.clone();
        let d = match id {
            "file.find_missing_audio" if !cfg!(target_arch = "wasm32") => {
                self.open_missing_audio_finder(e, None);
                return true;
            }
            "clip.clear" => {
                let ed = &e.session().edit;
                return self.open_clear(e, ed.selected_clips.clone(), ed.selected_sources.clone());
            }
            "clip.unloop" => Dialog::Unloop { clips: unloop_clips },
            "setup.disk_allocation" => Dialog::DiskAllocation(disk_allocation::DiskAllocation::new(e.session())),
            "track.new" => Dialog::NewTracks(new_tracks::NewTracks::default()),
            "track.rename_batch" => {
                let tracks = e.header_tracks();
                if tracks.is_empty() {
                    return false;
                }
                Dialog::BatchTrackRename(batch_track_rename::BatchTrackRename::new(tracks))
            }
            "track.duplicate" => {
                self.open_duplicate_tracks(e.header_tracks());
                return true;
            }
            "track.delete" => return self.open_delete_folder_tracks(e.session(), e.header_tracks()),
            "track.save_preset" => {
                let Some(track) = e.header_tracks().first().and_then(|id| e.session().track(*id)) else { return false };
                let folder = track.is_folder();
                let recall = if folder { PresetRecall::FOLDER } else { PresetRecall::LEGACY };
                Dialog::TrackPreset {
                    track: track.id,
                    path: format!("{home}/{name} Track Preset.json"),
                    tags: String::new(),
                    include_members: folder.then_some(true),
                    recall,
                }
            }
            "track.recall_preset_inserts" | "track.recall_preset_sends" => {
                let Some(track) = e.header_tracks().first().copied() else { return false };
                if id == "track.recall_preset_inserts" {
                    self.open_recall_preset_inserts(track);
                } else {
                    self.open_recall_preset_sends(track);
                }
                return true;
            }
            "track.import_presets" => Dialog::ImportPresets(import_presets::ImportPresets::default()),
            "setup.midi_external_monitor" => Dialog::ExternalMidiMonitor(external_midi_monitor::ExternalMidiMonitorForm::new(e.session())),
            "track.midi_program_output" => {
                let Some(track) = soundcraft_engine::cmd::midi_patch_track(e) else { return false };
                Dialog::MidiProgram(midi_program::MidiProgramForm::new(e.session(), track))
            }
            "track.midi_patch_names" => {
                let Some(track) = soundcraft_engine::cmd::midi_patch_track(e) else { return false };
                Dialog::MidiPatch(midi_patch::MidiPatchPicker::new(e.session(), track))
            }
            "shared_project.open" | "shared_project.status" => Dialog::SharedProjects(shared_projects::SharedProjects::new(e)),
            "shared_project.create" | "shared_project.export_local" => {
                Dialog::SharedProjectTransfer(shared_project_transfer::SharedProjectTransfer::new(e, id == "shared_project.create"))
            }
            "shared_project.checkpoints" => Dialog::SharedProjectCheckpoints(shared_project_checkpoints::SharedProjectCheckpoints::new(e)),
            "shared_project.revisions" => Dialog::SharedProjectVersions(shared_project_versions::SharedProjectVersions::new(e)),
            "session.new" => Dialog::NewSession {
                name: "Untitled".into(),
                sample_rate: 48_000,
                bit_depth: BitDepthSetting::default(),
                recording_format: RecordingFormat::default(),
                split_mono: false,
                demo: false,
                location: String::new(),
                template_path: String::new(),
                template_category: None,
                io_profile: String::new(),
            },
            "file.import_audio" => Dialog::PathPrompt { cmd: id.into(), title: "Import Audio".into(), path: home, key: "path".into() },
            "file.import_wave_slices" => Dialog::ImportSlicedWave { command: "file.import_wave_slices", path: home, source_bpm: None },
            #[cfg(not(target_arch = "wasm32"))]
            "file.import_rex" => Dialog::ImportSlicedWave { command: "file.import_rex", path: home, source_bpm: None },
            "file.import_midi" => Dialog::ImportMidi {
                path: home,
                split_channels: false,
                track_kind: "instrument",
                tempo_map: true,
                key_signatures: false,
                markers: false,
            },
            "file.import_cd_track" => Dialog::ImportCdTrack { path: String::new(), number: 1 },
            "file.import_video" => Dialog::ImportVideo(ImportVideoForm { import_audio: true, gap_seconds: "0".into(), ..Default::default() }),
            "file.bounce_movie" => Dialog::BounceMovie {
                path: bounce_dialog_path(e, "mov"),
                picture: true,
                source_picture: false,
                burn_timecode: false,
                picture_codec: Default::default(),
                picture_bitrate: None,
                color_space: Default::default(),
                timecode: true,
                audio: Default::default(),
                sources: vec![None],
            },
            "file.import_adm" => Dialog::AdmImport(adm_import::AdmImport::default()),
            "file.export_adm" | "file.export_adm_bundle" => {
                let name = soundcraft_engine::io::sanitize_name(&e.session().name);
                let path = std::path::Path::new(&bounce_dialog_path(e, "wav")).with_file_name(format!("{name} ADM.wav"));
                Dialog::AdmExport { cmd: id.into(), path: path.to_string_lossy().into_owned(), options: adm_export::AdmExport::default() }
            }
            "file.import_session_data" => Dialog::ImportSessionData {
                path: home,
                mode: SessionImportMode::NewTracks,
                overlay_playlists: false,
                preserve_track_folders: false,
                attributes: SessionImportAttributes::default(),
                link_media: false,
                placement: SessionImportPlacement::Relative,
                destination_timecode: e.session().format_position(e.session().edit.selection.start, soundcraft_time::TimeFormat::Timecode),
                source_track: String::new(),
                destination_track: e.session().edit.selected_tracks.first().copied(),
                marker_rulers: [true, false, false, false, false],
                marker_offset: "0".to_owned(),
                match_tracks: MatchDraft::default(),
            },
            "track.bounce" => {
                let tracks = e.header_tracks();
                let [track] = tracks.as_slice() else { return false };
                let Some(source) = e.session().track(*track) else { return false };
                let name = soundcraft_engine::io::sanitize_name(&source.name);
                let path = std::path::Path::new(&bounce_dialog_path(e, "wav")).with_file_name(format!("{name} Bounce.wav"));
                Dialog::TrackBounce { track: *track, path: path.to_string_lossy().into_owned(), include_mix_controls: false }
            }
            #[cfg(not(target_arch = "wasm32"))]
            "file.print_score" => Dialog::ScorePrint(Box::new(score_print::ScorePrint::new(e))),
            "session.open" => Dialog::PathPrompt { cmd: id.into(), title: "Open Session".into(), path: home, key: "path".into() },
            #[cfg(not(target_arch = "wasm32"))]
            "file.export_ptx" => Dialog::PathPrompt {
                cmd: id.into(),
                title: "Export Pro Tools Session".into(),
                path: std::path::Path::new(&home).join("Pro Tools Export").join("Session.ptx").to_string_lossy().into_owned(),
                key: "path".into(),
            },
            "session.open_safe_mode" => {
                Dialog::PathPrompt { cmd: id.into(), title: "Open Session in Safe Mode".into(), path: home, key: "path".into() }
            }
            "session.cloud_backup_enable" | "session.cloud_backup_disable" => {
                Dialog::PathPrompt { cmd: id.into(), title: "Cloud Backup Folder".into(), path: home, key: "path".into() }
            }
            "session.save_copy_sketch" => {
                Dialog::PathPrompt { cmd: id.into(), title: "Save Session Copy with Sketch".into(), path: home, key: "path".into() }
            }
            "session.missing_plugins" => {
                self.open_missing_plugins(e, soundcraft_engine::io::missing_plugins(e.session()));
                return true;
            }
            "clip.expand_field_recorder" => Dialog::FieldRecorderExpansion(field_recorder_expand::FieldRecorderExpansion::new(e)),
            "clip.expand_field_recorder_takes" => Dialog::FieldRecorderTakes(field_recorder_takes::FieldRecorderTakes::new(e.session())),
            "clip.replace_field_recorder_channel" => {
                let [clip] = e.session().edit.selected_clips.as_slice() else { return false };
                self.open_field_recorder_match(e, *clip);
                return true;
            }
            "file.relink_audio_identity" => {
                return match e.session().edit.selected_sources.as_slice() {
                    [source] => self.open_relink_audio(e, *source),
                    _ => false,
                };
            }
            "file.substitute_missing_audio" => {
                return match e.session().edit.selected_sources.as_slice() {
                    [source] => self.open_audio_substitute(e, *source),
                    _ => false,
                };
            }
            "session.save_template" => Dialog::SaveSessionTemplate {
                path: if home.is_empty() { format!("{name} Template.scraft") } else { format!("{home}/{name} Template.scraft") },
                category: String::new(),
                include_media: false,
            },
            "setup.midi_studio" => Dialog::MidiStudio(StudioDraft::default()),
            "session.save_copy" => Dialog::SaveSessionCopy {
                path: if home.is_empty() { format!("{name} Copy.scraft") } else { format!("{home}/{name} Copy/{name}.scraft") },
                include_picture: false,
                selected_range: false,
                active_playlists_only: false,
                compact_audio: false,
                compact_handles_ms: 100.0,
                omit_elastic_renders: false,
                preserve_folders: false,
                convert_audio: false,
                audio_format: EncodeFormat::Wav,
                sample_rate: None,
                bit_depth: e.session().bit_depth,
                dither: true,
            },
            "file.export_session_text" => Dialog::SessionText(session_text::SessionTextDialog::new(e.session(), &home)),
            "session.save" if e.path.is_some() => return false,
            "session.save" | "session.save_as" => Dialog::PathPrompt {
                cmd: "session.save_as".into(),
                title: "Save Session As".into(),
                // The browser has no folders: the name becomes the bundle file's name.
                path: if home.is_empty() {
                    format!("{name}.{}", soundcraft_engine::io::BUNDLE_EXTENSION)
                } else {
                    format!("{home}/{name}/{name}.scraft")
                },
                key: "path".into(),
            },
            "edit.repeat" => Dialog::Number { cmd: id.into(), title: "Repeat".into(), key: "count".into(), value: 2.0, suffix: "times".into() },
            "edit.shift" => {
                Dialog::Number { cmd: id.into(), title: "Shift (seconds)".into(), key: "by_seconds".into(), value: 1.0, suffix: "s".into() }
            }
            "event.meter" => meter_change_dialog(e.session(), e.session().edit.selection.start),
            "event.identify_beat" if e.session().edit.selection.is_empty() => beat_anchor_dialog(e.session(), e.session().edit.selection.start),
            "event.add_key_change" => key_change_dialog(e.session(), e.session().edit.selection.start),
            "event.renumber_bars" => {
                let s = e.session();
                let at = s.edit.selection.start.max(0);
                let bar = s.tempo.bar_beat_at(at, s.sample_rate).bar.saturating_add(s.bar_number_offset());
                Dialog::RenumberBars { at, bar }
            }
            "edit.extract_audio_as_midi" => Dialog::AudioMidiExtraction(audio_midi_extract::AudioMidiExtraction::default()),
            "clip.group_gain" => {
                let Some(group) = soundcraft_engine::cmd::selected_clip_group_gain(e) else { return false };
                Dialog::ClipGroupGain(clip_group_gain::GroupGain::new(group))
            }
            "clip.elastic_properties" => {
                let Some(properties) = elastic_properties::ElasticProperties::new(e) else { return false };
                Dialog::ElasticProperties(properties)
            }
            "clip.pitch_shift" => {
                let Some(value) = soundcraft_engine::cmd::selected_pitch_shift(e) else { return false };
                Dialog::Number { cmd: id.into(), title: "Pitch Shift".into(), key: "semitones".into(), value, suffix: "semitones".into() }
            }
            "event.transpose" => {
                Dialog::Number { cmd: id.into(), title: "Transpose".into(), key: "semitones".into(), value: 12.0, suffix: "semitones".into() }
            }
            "event.quantize" => Dialog::Quantize { strength: 100.0, releases: false, random: 0 },
            "event.input_quantize" => {
                let s = e.session();
                let options = soundcraft_engine::cmd::input_quantize_options(s);
                Dialog::InputQuantize {
                    enabled: s.edit.flag("midi.input_quantize"),
                    grid: options.grid_ticks,
                    strength: s.edit.value("midi.input_quantize.strength", 100.0),
                    swing: s.edit.value("midi.input_quantize.swing", 0.0),
                }
            }
            "automation.copy_to_send" => {
                let tracks = e.target_tracks();
                let session = e.session();
                let available = std::array::from_fn(|slot| {
                    !tracks.is_empty()
                        && tracks.iter().all(|id| {
                            session
                                .track(*id)
                                .and_then(|track| track.mixer.sends.get(slot))
                                .and_then(Option::as_ref)
                                .is_some_and(|send| matches!(send.target, soundcraft_model::Route::Bus(bus) if session.bus(bus).is_some()))
                        })
                });
                let mut sends = [false; SEND_SLOTS];
                if let Some(first) = available.iter().position(|available| *available) {
                    sends[first] = true;
                }
                let pan_compatible = std::array::from_fn(|slot| {
                    available[slot]
                        && tracks.iter().all(|id| {
                            let Some(track) = session.track(*id) else { return false };
                            track.mixer.sends.get(slot).and_then(Option::as_ref).is_some_and(|send| {
                                let soundcraft_model::Route::Bus(bus) = send.target else { return false };
                                session.bus(bus).is_some_and(|bus| soundcraft_model::send_pan_width_compatible(track, bus.format))
                            })
                        })
                });
                Dialog::CopyToSends(CopyToSends {
                    tracks: tracks.into_iter().map(|id| id.0).collect(),
                    available,
                    pan_compatible,
                    sends,
                    properties: [true, false, true],
                    envelopes: false,
                })
            }
            "edit.offset_crossfade_in" | "edit.offset_crossfade_out" => {
                let incoming = id == "edit.offset_crossfade_in";
                let Some(offset) = soundcraft_engine::cmd::selected_crossfade_curve_offset(e, incoming) else { return false };
                let title = if incoming { "Offset Incoming Curve" } else { "Offset Outgoing Curve" };
                Dialog::Number { cmd: id.into(), title: title.into(), key: "offset".into(), value: offset as f64, suffix: "samples".into() }
            }
            "edit.fades_create" => Dialog::Fades { shape: "equal power".into(), adjust_existing_shape: false, preset_name: String::new() },
            "edit.strip_silence" => {
                let StripValues([threshold, min_ms, pre_ms, post_ms]) = self.strip_values;
                Dialog::StripSilence { threshold, min_ms, pre_ms, post_ms }
            }
            "track.group" => {
                let s = e.session();
                let members = s.tracks.iter().map(|t| (t.id.0, t.name.clone(), s.edit.selected_tracks.contains(&t.id))).collect();
                Dialog::Group {
                    id: None,
                    name: format!("Group {}", s.groups.len() + 1),
                    key: String::new(),
                    edit: true,
                    mix: true,
                    playlists: false,
                    follow_shared: false,
                    preset_name: String::new(),
                    links: GroupLinkPreset::default(),
                    members,
                }
            }
            "track.group_shared_links" => {
                let attributes = soundcraft_engine::group_links::shared_attributes(&e.session().edit);
                Dialog::SharedGroupLinks(GroupLinkPreset::from_attributes(&attributes))
            }
            "setup.session" => Dialog::Session {
                frame_rate: e.session().frame_rate.label().into(),
                feet_frames_rate: e.session().feet_frames_rate_override(),
                bit_depth: session_depth_arg(e.session().bit_depth).into(),
                recording_format: RecordingFormat::of(e.session()),
                split_mono: soundcraft_model::recording::split_mono(e.session()),
                pan_depth_db: soundcraft_model::stereo_pan_depth(&e.session().edit),
                meter_timing: soundcraft_model::meter_timing::MeterTiming::of(&e.session().edit),
            },
            "file.score_setup" => {
                let s = soundcraft_engine::score::ScoreSetup::from_session(e.session());
                Dialog::ScoreSetup {
                    title: s.title,
                    composer: s.composer,
                    bars_per_system: s.bars_per_system,
                    show_track_names: s.show_track_names,
                    credits: ScoreEditorCredits::from_session(e.session()),
                    paper: ScorePaper::from_session(e.session()),
                    display_grid: WrittenRhythmGrid::session_default(e.session()),
                }
            }
            "clip.auto_rename" => return self.open_auto_rename(e, e.session().edit.selected_clips.clone()),
            "clip.rename_batch" => return self.open_batch_rename(e, soundcraft_engine::cmd::clip_ids_param(e, &json!({}))),
            "clip.rename" => {
                let target = soundcraft_engine::cmd::clip_ids_param(e, &json!({})).first().and_then(|id| e.session().find_clip(*id));
                let Some((_, clip)) = target else { return false };
                Dialog::RenameClip { id: clip.id, name: clip.name.clone() }
            }
            "clip.capture" => Dialog::CaptureClip { name: String::new() },
            "clip.loop" => {
                let clips = soundcraft_engine::cmd::clip_ids_param(e, &json!({}));
                let s = e.session();
                let mut clips = clips.iter().filter_map(|id| s.find_clip(*id).map(|(_, clip)| clip));
                let Some(clip) = clips.next() else { return false };
                let crossfade = (clip.is_audio() || clips.any(|clip| clip.is_audio())).then(LoopFadeDialog::default);
                let format = s.edit.main_counter;
                let exact = clip.length.saturating_mul(4);
                let length = soundcraft_time::format_length(clip.start, exact, format, s.sample_rate, &s.tempo, s.timebase_rate(format));
                Dialog::Loop { by: LoopBy::Count, count: 4, length: length.clone(), format, start: clip.start, filled: (length, exact), crossfade }
            }
            _ => match path_dialog(id, &home, &name) {
                Some(d) => d,
                None => return false,
            },
        };
        self.set(d);
        true
    }
}

fn clear_message(s: &Session, clips: &[ClipId], sources: &[SourceId]) -> Option<String> {
    let listed: std::collections::BTreeSet<ClipId> = clips.iter().copied().collect();
    let names: Vec<&str> = s.tracks.iter().flat_map(|t| t.clips()).filter(|c| listed.contains(&c.id)).map(|c| c.name.as_str()).collect();
    let files: Vec<_> = sources.iter().filter_map(|id| s.source(*id)).collect();
    let count = |n: usize, what: &str| {
        if n == 1 { crate::localized_format!("1 {what}", what = what) } else { crate::localized_format!("{n} {what}s", n = n, what = what) }
    };
    let what = match (names.as_slice(), files.as_slice()) {
        ([], []) => return None,
        ([name], []) => crate::localized_format!("the clip \"{name}\"", name = name),
        ([], [f]) => crate::localized_format!("the file \"{name}\"", name = f.name),
        (c, []) => count(c.len(), crate::localization::text("clip")),
        ([], f) => count(f.len(), crate::localization::text("file")),
        (c, f) => crate::localized_format!(
            "{clips} and {files}",
            clips = count(c.len(), crate::localization::text("clip")),
            files = count(f.len(), crate::localization::text("file"))
        ),
    };
    let mut text = crate::localized_format!("Remove {what} from the session?", what = what);
    let used: Vec<(&str, usize)> =
        files.iter().map(|f| (f.name.as_str(), s.clips_using(f.id).filter(|c| !listed.contains(&c.id)).count())).filter(|(_, n)| *n > 0).collect();
    let n: usize = used.iter().map(|u| u.1).sum();
    let users = if n == 1 {
        crate::localization::text("a clip on the timeline, which is removed too.").to_owned()
    } else {
        crate::localized_format!("{n} clips on the timeline, which are removed too.", n = n)
    };
    match used.as_slice() {
        [] => {}
        [_] if files.len() == 1 => text += &crate::localized_format!(" It is used by {users}", users = users),
        u if u.len() == files.len() => text += &crate::localized_format!(" They are used by {users}", users = users),
        [(name, _)] => text += &crate::localized_format!(" \"{name}\" is used by {users}", name = name, users = users),
        many => text += &crate::localized_format!(" {n} of the files are used by {users}", n = many.len(), users = users),
    }
    if !files.is_empty() && files.iter().all(|f| !f.unsaved) {
        text += if files.len() == 1 {
            crate::localization::text(" The file stays on disk.")
        } else {
            crate::localization::text(" The files stay on disk.")
        };
    }
    Some(text)
}

/// The file a bounce in `format` writes for the path in the form: the path itself when its
/// extension already names the format (`Mix.aifc` and `Mix.AIFF` stay as picked, so the file
/// the save dialog confirmed is the one written), otherwise the path with the format's extension.
pub fn bounce_path(path: &str, format: EncodeFormat) -> std::path::PathBuf {
    let p = std::path::Path::new(path);
    let named = p.extension().and_then(std::ffi::OsStr::to_str).and_then(craft_audio::encode_format_for);
    if named == Some(format) { p.to_path_buf() } else { p.with_extension(format.extension()) }
}

/// The Bounce form's file row: a path field and a Browse button that also picks the format.
fn bounce_file_row(app: &mut SoundApp, ui: &mut egui::Ui, path: &mut String, format: &mut EncodeFormat) {
    ui.horizontal(|ui| {
        ui.label(crate::localization::text("File"));
        crate::widgets::named_text_field(ui.add(egui::TextEdit::singleline(path).desired_width(420.0)), crate::localization::text("File"));
        if let Some(pick) = &app.services.pick_save
            && ui.button(crate::localization::text("Browse…")).clicked()
            && let Some(p) = pick("file.bounce_mix", std::path::Path::new(path.as_str()))
        {
            match unicode(&p) {
                Ok(text) => {
                    *path = text.to_owned();
                    if let Some(picked) = p.extension().and_then(std::ffi::OsStr::to_str).and_then(craft_audio::encode_format_for) {
                        *format = picked;
                    }
                }
                Err(e) => app.ui.status = crate::localization::error_text(&e.to_string()),
            }
        }
    });
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ClipExportPrecision {
    depth: BitDepthSetting,
    dither: bool,
}

fn export_clips_form(
    app: &mut SoundApp,
    ui: &mut egui::Ui,
    path: &mut String,
    format: &mut EncodeFormat,
    rate: &mut Option<u32>,
    precision: &mut ClipExportPrecision,
    enter: bool,
) -> Option<Value> {
    ui.horizontal(|ui| {
        crate::widgets::named_text_field(ui.add(egui::TextEdit::singleline(path).desired_width(420.0)), crate::localization::text("Folder path"));
        if let Some(pick) = &app.services.pick_folder
            && ui.button(crate::localization::text("Browse…")).clicked()
            && let Some(folder) = pick(std::path::Path::new(path.as_str()))
        {
            match unicode(&folder) {
                Ok(text) => *path = text.to_owned(),
                Err(error) => app.ui.status = crate::localization::error_text(&error.to_string()),
            }
        }
    });
    encode_format_form(ui, format);
    let valid_rate = output_rate_form(ui, app.engine.session().sample_rate, *format, rate);
    let pcm = !format.is_lossy();
    let effective = pcm.then(|| clip_precision_form(ui, *format, precision));
    buttons_enabled(ui, "Export", enter, valid_rate && !path.trim().is_empty()).then(|| {
        let mut params = json!({"dir": path, "format": format.extension()});
        if let Some(rate) = *rate {
            params["sample_rate"] = json!(rate);
        }
        if let Some((depth, dither)) = effective {
            params["bit_depth"] = json!(session_depth_arg(depth));
            params["dither"] = json!(dither);
        }
        params
    })
}

fn clip_precision_form(ui: &mut egui::Ui, format: EncodeFormat, precision: &mut ClipExportPrecision) -> (BitDepthSetting, bool) {
    let float = matches!(format, EncodeFormat::Wav | EncodeFormat::Aiff);
    let mut depth = if !float && precision.depth == BitDepthSetting::Float32 { BitDepthSetting::Int24 } else { precision.depth };
    egui::ComboBox::from_label(crate::localization::text("Bit depth")).selected_text(crate::localization::text(session_depth_label(depth))).show_ui(
        ui,
        |ui| {
            for choice in [BitDepthSetting::Int16, BitDepthSetting::Int24, BitDepthSetting::Float32] {
                if (float || choice != BitDepthSetting::Float32)
                    && ui.selectable_value(&mut depth, choice, crate::localization::text(session_depth_label(choice))).clicked()
                {
                    precision.depth = choice;
                }
            }
        },
    );
    let integer = depth != BitDepthSetting::Float32;
    ui.add_enabled_ui(integer, |ui| crate::widgets::checkbox(ui, &mut precision.dither, crate::localization::text("Dither (TPDF)")));
    (depth, integer && precision.dither)
}

fn encode_format_form(ui: &mut egui::Ui, format: &mut EncodeFormat) {
    let label = |format: EncodeFormat| match format {
        EncodeFormat::Mp3 => "MP3",
        EncodeFormat::Aac => crate::localization::text("AAC (M4A)"),
        _ => format.container().name(),
    };
    egui::ComboBox::from_label(crate::localization::text("Format")).selected_text(label(*format)).show_ui(ui, |ui| {
        for &choice in EncodeFormat::ALL.iter().filter(|format| format.is_built()) {
            ui.selectable_value(format, choice, label(choice));
        }
    });
}

/// The path prompt's form; the command to run once it is confirmed.
fn path_prompt_form(app: &mut SoundApp, ui: &mut egui::Ui, cmd: &str, path: &mut String, key: &str, enter: bool) -> Option<(String, Value)> {
    let label = if key == "dir" { crate::localization::text("Folder path") } else { crate::localization::text("File path") };
    crate::widgets::named_text_field(ui.add(egui::TextEdit::singleline(path).desired_width(420.0)), label);
    let mut picked = None;
    let saving = matches!(
        cmd,
        "session.save_as"
            | "session.save_copy"
            | "session.save_template"
            | "track.save_preset"
            | "setup.midi_studio_export"
            | "clip.save_effects_preset"
            | "setup.io_profile_export"
            | "track.bounce"
            | "session.export_missing_plugins"
            | "file.export_mxf_audio"
            | "file.export_aaf"
            | "file.export_midi"
            | "file.export_clip_groups"
            | "file.export_omf"
            | "file.export_ptx"
            | "file.export_adm"
            | "file.export_adm_bundle"
            | "file.export_session_text"
            | "file.bounce_movie"
    );
    let extensions: &[&str] = match cmd {
        "file.import_omf" => &["omf"],
        "clip.recall_effects_preset" | "clip.save_effects_preset" => &["scfx"],
        "file.import_clip_groups" => &["scgrp"],
        "setup.import_midi_patch_names" => &["midnam"],
        "file.import_cd_track" => &["cue"],
        "file.import_wave_slices" => &["wav", "wave", "rf64"],
        "file.import_rex" => &["rex", "rx2"],
        "setup.midi_studio_import" | "setup.io_profile_import" => &["json"],
        _ => &[],
    };
    // Import Audio picks several files at once; every other open dialog takes one.
    let multi = cmd == "file.import_audio" && app.services.pick_open_many.is_some();
    if multi
        && let Some(pick) = &app.services.pick_open_many
        && ui.button(crate::localization::text("Browse…")).clicked()
    {
        let mut files = pick(cmd);
        if files.len() > 1 {
            let texts: Result<Vec<&str>, _> = files.iter().map(|f| unicode(f)).collect();
            match texts {
                Ok(texts) => return Some((cmd.to_string(), json!({"paths": texts}))),
                Err(e) => app.ui.status = crate::localization::error_text(&e.to_string()),
            }
        } else {
            picked = files.pop();
        }
    }
    if let Some(pick) = &app.services.pick_open
        && !multi
        && !saving
        && key != "dir"
        && ui.button(crate::localization::text("Browse…")).clicked()
        && let Some(p) = pick(cmd, extensions)
    {
        picked = Some(p);
    }
    if let Some(pick) = &app.services.pick_folder
        && key == "dir"
        && ui.button(crate::localization::text("Browse…")).clicked()
        && let Some(p) = pick(std::path::Path::new(path.as_str()))
    {
        picked = Some(p);
    }
    if let Some(pick) = &app.services.pick_save
        && saving
        && cmd != "file.export_ptx"
        && ui.button(crate::localization::text("Browse…")).clicked()
        && let Some(p) = pick(cmd, std::path::Path::new(path.as_str()))
    {
        picked = Some(p);
    }
    if cmd == "file.export_ptx" {
        ui.small(crate::localization::text("Enter a .ptx path in a new folder for the session and linked audio."));
        let current = std::path::Path::new(path.as_str());
        let parent = current.parent().and_then(std::path::Path::parent).unwrap_or(current);
        if let Some(pick) = &app.services.pick_folder
            && ui.button(crate::localization::text("Choose export parent…")).clicked()
            && let Some(folder) = pick(parent)
        {
            let basename = current.file_name().unwrap_or(std::ffi::OsStr::new("Session.ptx"));
            picked = Some(folder.join("Pro Tools Export").join(basename));
        }
    }
    match picked.as_deref().map(unicode) {
        Some(Ok(text)) => *path = text.to_owned(),
        Some(Err(e)) => app.ui.status = crate::localization::error_text(&e.to_string()),
        None => {}
    }
    let file = match cmd {
        "file.export_session_text"
        | "file.bounce_movie"
        | "setup.midi_studio_export"
        | "setup.io_profile_export"
        | "file.export_adm"
        | "file.export_adm_bundle" => std::path::PathBuf::from(path.as_str()),
        "file.export_ptx" => std::path::PathBuf::from(path.as_str()),
        "track.bounce" => {
            let path = std::path::PathBuf::from(path.as_str());
            if path.extension().is_none() { path.with_extension("wav") } else { path }
        }
        _ => soundcraft_engine::io::session_file(path),
    };
    let replaces = soundcraft_engine::file_access::check_write(&file).is_ok() && soundcraft_engine::io::replaces(&app.engine, cmd, &file);
    if replaces {
        ui.label(crate::localized_format!("“{}” already exists. Do you want to replace it?", file.file_name().unwrap_or_default().to_string_lossy()));
    }
    let submit = if cmd == "session.export_missing_plugins" {
        "Export Report"
    } else if cmd == "file.relink_audio_identity" {
        "Find Matching Audio"
    } else if cmd == "file.substitute_missing_audio" {
        "Use Substitute"
    } else if replaces {
        "Replace"
    } else if cmd == "track.bounce" {
        "Bounce"
    } else if cmd == "file.export_session_text" {
        "Export Report"
    } else if cmd == "file.bounce_movie" {
        "Bounce"
    } else {
        "OK"
    };
    if buttons(ui, crate::localization::text(submit), enter && !replaces) {
        let mut v = json!({});
        v[key] = json!(path);
        if replaces {
            v["replace"] = json!(true);
        }
        return Some((cmd.to_string(), v));
    }
    None
}

fn track_preset_form(
    app: &mut SoundApp,
    ui: &mut egui::Ui,
    track: TrackId,
    path: &mut String,
    include_members: &mut Option<bool>,
    recall: &mut PresetRecall,
    enter: bool,
) -> Option<(String, Value)> {
    if let Some(include) = include_members {
        ui.checkbox(include, crate::localization::text("Include Member Tracks"));
    }
    ui.label(crate::localization::text("Recall by Default"));
    for (label, choice) in [
        ("Mixer Controls", &mut recall.mixer),
        ("Inserts", &mut recall.inserts),
        ("Sends", &mut recall.sends),
        ("Instrument", &mut recall.instrument),
        ("Automation", &mut recall.automation),
        ("Comments", &mut recall.comments),
    ] {
        ui.checkbox(choice, crate::localization::text(label));
    }
    let (cmd, mut params) = path_prompt_form(app, ui, "track.save_preset", path, "path", enter)?;
    params["track"] = json!(track);
    if let Some(include) = include_members {
        params["include_members"] = json!(include);
    }
    params["recall"] = json!(recall);
    Some((cmd, params))
}

fn missing_plugin_rows(ui: &mut egui::Ui, plugins: &[soundcraft_engine::io::MissingPlugin]) {
    if plugins.is_empty() {
        ui.label(crate::localization::text("No missing plug-ins"));
        return;
    }
    egui::ScrollArea::vertical().id_salt("missing_plugins").max_height(240.0).show(ui, |ui| {
        egui::Grid::new("missing_plugin_slots").striped(true).show(ui, |ui| {
            ui.strong(crate::localization::text("Track"));
            ui.strong(crate::localization::text("Slot"));
            ui.strong(crate::localization::text("Plug-in ID"));
            ui.end_row();
            for plugin in plugins {
                ui.label(&plugin.track_name);
                let slot = if plugin.slot == "instrument" { crate::localization::text("Instrument") } else { plugin.slot.as_str() };
                ui.label(slot);
                ui.label(&plugin.plugin_id);
                ui.end_row();
            }
        });
    });
}

fn import_session_data_form(app: &mut SoundApp, ui: &mut egui::Ui, d: &mut Dialog, enter: bool) -> Option<(String, Value)> {
    use SessionImportMode::{AutomationRange, ExistingTrack, MarkerRulers, MatchTracks, NewTracks};

    let Dialog::ImportSessionData {
        path,
        mode,
        overlay_playlists,
        preserve_track_folders,
        attributes,
        link_media,
        placement,
        destination_timecode,
        source_track,
        destination_track,
        marker_rulers,
        marker_offset,
        match_tracks,
    } = d
    else {
        return None;
    };
    egui::ComboBox::from_label(crate::localization::text("Import mode")).selected_text(crate::localization::text(mode.label())).show_ui(ui, |ui| {
        for choice in [NewTracks, ExistingTrack, MatchTracks, AutomationRange, MarkerRulers] {
            ui.selectable_value(mode, choice, crate::localization::text(choice.label()));
        }
    });
    if *mode == MarkerRulers {
        return import_marker_rulers_form(app, ui, path, marker_rulers, marker_offset, enter);
    }
    if *mode == MatchTracks {
        return session_import_matches::show(app, ui, path, match_tracks, enter);
    }
    if *mode != NewTracks {
        let session = app.engine.session();
        ui.label(crate::localization::text("Source track name"));
        crate::widgets::named_text_field(ui.text_edit_singleline(source_track), crate::localization::text("Source track name"));
        let name = destination_track.and_then(|id| session.track(id)).map(|track| track.name.as_str());
        egui::ComboBox::from_label(crate::localization::text("Destination track"))
            .selected_text(name.unwrap_or(crate::localization::text("Select a track")))
            .show_ui(ui, |ui| {
                for track in &session.tracks {
                    ui.selectable_value(destination_track, Some(track.id), &track.name);
                }
            });
    }
    if *mode == NewTracks {
        crate::widgets::checkbox(ui, preserve_track_folders, crate::localization::text("Preserve track folders"));
    }
    if *mode != AutomationRange {
        attributes.show(app, ui);
        if *mode == ExistingTrack && (!attributes.custom || attributes.clips) {
            crate::widgets::checkbox(ui, overlay_playlists, crate::localization::text("Overlay the donor’s active playlist"));
            if !*overlay_playlists {
                ui.label(crate::localization::text("Donor playlists replace the destination playlists."));
            }
        }
        if !cfg!(target_arch = "wasm32") && (!attributes.custom || attributes.clips || attributes.inserts) {
            crate::widgets::checkbox(ui, link_media, crate::localization::text("Link to the donor’s audio files"))
                .on_hover_text(crate::localization::text("Requires same-rate PCM WAV or AIFF. Leave unchecked to copy audio into this project."));
        }
        if !attributes.custom || attributes.clips {
            session_import_placement_form(ui, placement, destination_timecode);
        }
    }
    path_prompt_form(app, ui, "file.import_session_data", path, "path", enter).map(|(cmd, mut params)| {
        if *mode == AutomationRange {
            params["automation_from"] = json!(source_track.trim());
            params["automation_to"] = json!(destination_track);
        } else {
            if *mode == NewTracks && *preserve_track_folders {
                params["preserve_track_folders"] = json!(true);
            }
            if *mode == ExistingTrack {
                params["tracks"] = json!([source_track.trim()]);
                params["destination_track"] = json!(destination_track);
                if *overlay_playlists && (!attributes.custom || attributes.clips) {
                    params["playlist_mode"] = json!("overlay");
                }
            }
            if *link_media {
                params["media"] = json!("link");
            }
            if let Some(selected) = attributes.selected() {
                params["attributes"] = json!(selected);
            }
            if !attributes.custom || attributes.clips {
                session_import_placement_params(&mut params, *placement, destination_timecode);
            }
        }
        (cmd, params)
    })
}

fn import_marker_rulers_form(
    app: &mut SoundApp,
    ui: &mut egui::Ui,
    path: &mut String,
    rulers: &mut [bool; 5],
    offset: &mut String,
    enter: bool,
) -> Option<(String, Value)> {
    ui.horizontal_wrapped(|ui| {
        for (index, selected) in rulers.iter_mut().enumerate() {
            let number = index + 1;
            crate::widgets::checkbox(ui, selected, crate::localized_format!("Marker ruler {number}", number = number));
        }
    });
    let label = crate::localization::text("Marker offset (samples)");
    ui.label(label);
    crate::widgets::named_text_field(ui.add(egui::TextEdit::singleline(offset).desired_width(180.0)), label);
    path_prompt_form(app, ui, "file.import_session_data", path, "path", enter).map(|(cmd, mut params)| {
        params["marker_rulers"] = json!(rulers.iter().enumerate().filter_map(|(index, selected)| selected.then_some(index + 1)).collect::<Vec<_>>());
        params["marker_offset"] = json!(offset);
        (cmd, params)
    })
}

fn session_import_placement_params(params: &mut Value, placement: SessionImportPlacement, timecode: &str) {
    match placement {
        SessionImportPlacement::Relative => {}
        SessionImportPlacement::Absolute => params["timecode_mapping"] = json!("absolute"),
        SessionImportPlacement::Specified => {
            params["timecode_mapping"] = json!("specified");
            params["destination_timecode"] = json!(timecode);
        }
    }
}

fn session_import_placement_form(ui: &mut egui::Ui, placement: &mut SessionImportPlacement, destination_timecode: &mut String) {
    use SessionImportPlacement::{Absolute, Relative, Specified};

    egui::ComboBox::from_label(crate::localization::text("Donor session start")).selected_text(crate::localization::text(placement.label())).show_ui(
        ui,
        |ui| {
            for choice in [Relative, Absolute, Specified] {
                ui.selectable_value(placement, choice, crate::localization::text(choice.label()));
            }
        },
    );
    if *placement == Specified {
        let label = crate::localization::text("Destination timecode");
        ui.label(label);
        crate::widgets::named_text_field(ui.text_edit_singleline(destination_timecode), label);
    }
}

/// The Strip Silence form: the Strip Silence command to run, or the values to carry into Rename.
fn strip_silence_form(
    ui: &mut egui::Ui,
    values: &mut [f64; 4],
    strip_names: &StripNames,
    enter: bool,
) -> (Option<(String, Value)>, Option<[f64; 4]>) {
    let mut action = None;
    let mut rename_from = None;
    let [threshold, min_ms, pre_ms, post_ms] = values;
    let before = [*threshold, *min_ms, *pre_ms, *post_ms];
    crate::widgets::fine_slider(ui, threshold, -96.0..=0.0, crate::localization::text("Threshold dB"));
    crate::widgets::fine_slider(ui, min_ms, 0.0..=4000.0, crate::localization::text("Min strip duration ms"));
    crate::widgets::fine_slider(ui, pre_ms, 0.0..=500.0, crate::localization::text("Clip start pad ms"));
    crate::widgets::fine_slider(ui, post_ms, 0.0..=2000.0, crate::localization::text("Clip end pad ms"));
    let values = [*threshold, *min_ms, *pre_ms, *post_ms];
    // The Edit window is drawn before this window, so it draws the rectangles for new values in the next frame.
    if values != before {
        ui.ctx().request_repaint();
    }
    if !strip_names.name.trim().is_empty() {
        let names = format!("New clips are named {}, {} and so on.", strip_names.clip_name(0), strip_names.clip_name(1));
        ui.label(egui::RichText::new(names).small().color(Tokens::current().text_dim));
    }
    ui.separator();
    ui.horizontal(|ui| {
        let mut mode = None;
        let mut rename = false;
        if ui.button(crate::localization::text("Extract")).clicked() {
            mode = Some("extract");
        }
        if ui.button(crate::localization::text("Rename…")).clicked() {
            rename = true;
        }
        if ui.button(crate::localization::text("Separate")).clicked() {
            mode = Some("separate");
        }
        // Enter on a focused Extract or Separate clicks that button, so Enter presses Strip only when neither was clicked.
        // The button is its own string ("Strip Silence"), not the Channel Strip plug-in's
        // short name "Strip", so translations can give them different words (#1610).
        if buttons(ui, "Strip Silence", enter) && mode.is_none() {
            mode = Some("strip");
        }
        // Enter on a focused Rename… also presses Strip, so Rename… goes first.
        if rename {
            rename_from = Some(values);
        } else if let Some(mode) = mode {
            action = Some(strip_silence_action(mode, values, strip_names));
        }
    });
    (action, rename_from)
}

fn copy_to_sends_form(ui: &mut egui::Ui, draft: &mut CopyToSends, enter: bool) -> Option<(String, Value)> {
    let CopyToSends { tracks, available, pan_compatible, sends, properties, envelopes } = draft;
    ui.horizontal(|ui| {
        ui.radio_value(envelopes, false, crate::localization::text("Current Mix Values"));
        ui.radio_value(envelopes, true, crate::localization::text("Automation Envelopes"));
    });
    if !available.iter().any(|available| *available) {
        ui.label(crate::localization::text("The selected tracks have no assigned send slots in common."));
    }
    ui.horizontal_wrapped(|ui| {
        for (slot, selected) in sends.iter_mut().enumerate() {
            if available[slot] {
                ui.checkbox(selected, crate::localized_format!("Send {}", char::from(b'A' + slot as u8)));
            }
        }
    });
    let can_pan = sends.iter().zip(pan_compatible.iter()).all(|(selected, compatible)| !selected || *compatible);
    if !can_pan {
        properties[1] = false;
    }
    ui.horizontal(|ui| {
        ui.checkbox(&mut properties[0], crate::localization::text("Volume"));
        ui.add_enabled(can_pan, egui::Checkbox::new(&mut properties[1], crate::localization::text("Pan")))
            .on_disabled_hover_text(crate::localization::text("Copying pan requires a mono track sending to a stereo bus."));
        ui.checkbox(&mut properties[2], crate::localization::text("Mute"));
    });
    let can_copy = sends.iter().any(|send| *send) && properties.iter().any(|property| *property);
    if buttons_enabled(ui, "Copy", enter, can_copy) {
        let sends: Vec<_> = sends.iter().enumerate().filter_map(|(slot, selected)| selected.then_some(slot)).collect();
        let parameters: Vec<_> =
            ["volume", "pan", "mute"].into_iter().zip(properties.iter()).filter_map(|(name, selected)| selected.then_some(name)).collect();
        let command = if *envelopes { "automation.copy_to_send" } else { "mix.copy_current_to_sends" };
        return Some((command.into(), json!({"tracks": tracks, "sends": sends, "parameters": parameters})));
    }
    None
}

fn draw_delete_folder_tracks(ui: &mut egui::Ui, tracks: &[TrackId], keep: &mut bool, action: &mut Option<(String, Value)>) {
    ui.label(crate::localization::text("Keep the member tracks or delete them along with their folders?"));
    ui.horizontal(|ui| {
        if ui.button(crate::localization::text("Cancel")).clicked() {
            *keep = false;
        }
        for (label, include_members) in [("Keep Members", false), ("Delete Members", true)] {
            if ui.button(crate::localization::text(label)).clicked() {
                *action = Some(("track.delete".into(), json!({"tracks": tracks, "include_members": include_members})));
            }
        }
    });
}

type DialogCommand = (String, Value);

/// Show the open dialog, if any.
pub(crate) fn stop_fade_audition(app: &mut SoundApp) {
    if std::mem::take(&mut app.dialogs.fade_audition)
        && let Some(player) = &app.player
    {
        player.stop_scrub();
    }
}

fn discard_unowned_fade_audition(app: &mut SoundApp) {
    if !matches!(app.dialogs.open, Some(Dialog::Fades { .. })) {
        stop_fade_audition(app);
    }
}

pub fn show(app: &mut SoundApp, ctx: &egui::Context) {
    discard_unowned_fade_audition(app);
    audiosuite_window(app, ctx);
    crate::bounce::show(app, ctx);
    crate::import::show(app, ctx);
    // Whichever window shows, closing Strip Silence drops its rectangles and stops their scan.
    if !matches!(app.dialogs.open, Some(Dialog::StripSilence { .. } | Dialog::StripSilenceRename { .. })) {
        app.dialogs.strip_rectangles = StripRectangles::default();
    }
    let Some(mut d) = app.dialogs.open.take() else {
        app.dialogs.shown = false;
        return;
    };
    // On the first frame a dialog is drawn, clear the keyboard focus a widget outside it may still hold, and ignore Enter:
    // an Enter in that frame is the one that opened the dialog from a menu item or the command palette.
    let first_frame = !std::mem::replace(&mut app.dialogs.shown, true);
    if first_frame {
        ctx.memory_mut(|m| m.stop_text_input());
    }
    let mut keep = true;
    let mut action: Option<DialogCommand> = None;
    let mut bounce_params: Option<Value> = None;
    let mut track_bounce_params: Option<Value> = None;
    let mut record_to_replacement = false;
    let mut save_first: Option<DialogCommand> = None;
    let confirmed = matches!(d, Dialog::SaveChanges { .. });
    // Strip Silence's Rename button, and the naming scheme its dialog's OK keeps.
    let mut rename_from: Option<[f64; 4]> = None;
    let mut renamed: Option<StripNames> = None;
    let strip_names = app.dialogs.strip_names.clone();
    let title = match &d {
        Dialog::NewTracks(_) => "New Tracks",
        Dialog::DuplicateTracks(_) => "Duplicate Tracks",
        Dialog::DeleteFolderTracks(_) => "Delete Folder Tracks",
        Dialog::SessionLauncher => "Session Launcher",
        Dialog::NewSession { .. } => "New Session",
        Dialog::SaveSessionTemplate { .. } => "Save Session Template",
        Dialog::SaveSessionCopy { .. } => "Save Session Copy",
        Dialog::SessionText(_) => "Session Info as Text...",
        Dialog::SessionCredits(_) => "Edit Session Metadata",
        Dialog::MidiStudio(_) => "MIDI Studio",
        Dialog::MissingPlugins { .. } => "Missing Plug-ins",
        Dialog::RecoveredMedia { .. } => "Recovered Media Names",
        Dialog::MissingAudioFinder(_) => "Find Missing Audio",
        Dialog::RelinkAudio { substitute: false, .. } => "Relink Audio by Identity",
        Dialog::RelinkAudio { substitute: true, .. } => "Substitute Missing Audio",
        Dialog::DiskAllocation(_) => "Disk Allocation...",
        Dialog::RecoverRecording(_) => "Recover Recording Allocation",
        Dialog::ImportSessionData { .. } => "Import Session Data",
        Dialog::Bounce { .. } => "Bounce Mix",
        Dialog::BounceResults(_) => "Bounce Results",
        Dialog::BounceMovie { .. } => "Bounce Movie",
        Dialog::ExportClips { .. } => "Export Clips as Files...",
        Dialog::RenameTrack { .. } => "Rename Track",
        Dialog::RenameBus { .. } => "Rename bus…",
        Dialog::EditAlternatePlaylist { rename: Some(_), .. } => "Rename Alternate Playlist",
        Dialog::EditAlternatePlaylist { rename: None, .. } => "Delete Alternate Playlist",
        Dialog::RenameClip { .. } => "Rename Clip",
        Dialog::CaptureClip { .. } => "Capture Clip",
        Dialog::BatchRename(_) => "Batch Rename Clips",
        Dialog::ClipGroupGain(_) => "Group Gain Envelope",
        Dialog::NumberMarkers(_) => "Number Marker Names",
        Dialog::BatchTrackRename(_) => "Batch Rename Tracks",
        Dialog::RenameMarker { .. } => "Rename Marker",
        Dialog::ClearClips { .. } => "Clear",
        Dialog::Unloop { .. } => "Unloop",
        Dialog::SourceProperties(_) => "Audio Source Properties",
        Dialog::ElasticProperties(_) => "Elastic Properties",
        Dialog::AudioMidiExtraction(_) => "Extract MIDI from Audio",
        Dialog::TrackBounce { .. } => "Bounce Track",
        Dialog::PathPrompt { title, .. } | Dialog::ExportAaf { title, .. } | Dialog::ExportMidi { title, .. } | Dialog::Number { title, .. } => {
            title.as_str()
        }
        Dialog::AdmImport(_) => "Import ADM Master",
        Dialog::AdmExport { cmd, .. } if cmd == "file.export_adm_bundle" => "Export ADM Master and Re-renders",
        Dialog::AdmExport { .. } => "Export ADM Master",
        Dialog::ImportCdTrack { .. } => "Import Audio CD Track",
        Dialog::ImportMidi { .. } => "Import MIDI",
        Dialog::ImportSlicedWave { command: "file.import_rex", .. } => "Import Sliced REX Loop",
        Dialog::ImportSlicedWave { .. } => "Import Sliced WAVE Loop",
        Dialog::ImportVideo(_) => "Import Video",
        Dialog::FieldRecorderMatch(_) => "Match Field Recorder Channel",
        Dialog::FieldRecorderExpansion(_) => "Expand Field Recorder Channels",
        Dialog::FieldRecorderTakes(_) => "Expand Timecode Matches to Alternate Takes",
        Dialog::DisableElastic(_) => "Disable Elastic Audio",
        Dialog::TrackPreset { include_members: Some(_), .. } => "Save Folder Preset",
        Dialog::TrackPreset { .. } => "Save Track Preset",
        Dialog::ImportPresets(_) => "Import Track Presets",
        Dialog::PresetReceiver { .. } => "Create Aux from Preset",
        Dialog::RecallPresetComponent { component: PresetComponent::Inserts, .. } => "Recall Inserts from Track Preset",
        Dialog::RecallPresetComponent { component: PresetComponent::Sends, .. } => "Recall Sends from Track Preset",
        Dialog::Quantize { .. } => "Quantize strength",
        Dialog::InputQuantize { .. } => "Input Quantize",
        Dialog::TempoChange { .. } => "Tempo Change (BPM)",
        Dialog::TempoStretch { .. } => "Stretch Selected Tempos",
        Dialog::MeterChange { .. } => "Change Meter",
        Dialog::RenumberBars { .. } => "Renumber Bars",
        Dialog::BeatAnchor { .. } => "Anchor Beat",
        Dialog::MoveBeatAnchor { .. } => "Move Beat Anchor",
        Dialog::KeyChange { .. } => "Add Key Change",
        Dialog::Spot(_) => "Spot",
        Dialog::Fades { .. } => "Fades",
        Dialog::CopyToSends(_) => "Copy to Sends",
        Dialog::CreateSendReturn { .. } => "Create Aux Return",
        Dialog::StripSilence { .. } => "Strip Silence",
        Dialog::StripSilenceRename { .. } | Dialog::AutoRename { .. } => "Rename Selected Clips",
        Dialog::Group { id: None, .. } => "Create Group",
        Dialog::Group { id: Some(_), .. } => "Modify Group",
        Dialog::SharedGroupLinks(_) => "Shared Group Link Settings",
        Dialog::Session { .. } => "Session Setup",
        Dialog::MidiPatch(_) => "MIDI Patch Names",
        Dialog::MidiProgram(_) => "MIDI Program Output",
        Dialog::ScoreHandoff(_) => "Open Score in Notation App",
        Dialog::ExternalMidiMonitor(_) => "External MIDI Monitor",
        Dialog::SharedProjects(_) => "Shared Projects",
        Dialog::SharedProjectCheckpoints(_) => "Shared Project Checkpoints",
        Dialog::SharedProjectTransfer(transfer) => transfer.title(),
        Dialog::SharedProjectVersions(_) => "Shared Project Versions",
        Dialog::Loop { .. } => "Clip Looping",
        #[cfg(not(target_arch = "wasm32"))]
        Dialog::ScorePrint(_) => "Print Score",
        Dialog::ScoreSetup { .. } => "Score Setup",
        Dialog::SaveChanges { then } if then.0 == "session.revert" => "Revert to Saved",
        Dialog::SaveChanges { .. } => "Unsaved Changes",
    }
    .to_string();
    // egui treats Enter on a focused button, checkbox, radio button or combo box as a click, so Enter presses the default
    // button only when no widget has the keyboard focus or a text field has it. A held Enter's repeats do not press it.
    let fresh_enter =
        |i: &egui::InputState| i.events.iter().any(|e| matches!(e, egui::Event::Key { key: egui::Key::Enter, pressed: true, repeat: false, .. }));
    let enter = !first_frame && ctx.input(fresh_enter) && (!crate::framework::widget_has_keyboard(ctx) || ctx.text_edit_focused());
    let esc = crate::framework::escape_pressed(ctx);
    egui::Window::new(egui::RichText::new(crate::localization::text(&title)).font(bold(13.0)))
        .id(egui::Id::unique(&title))
        .collapsible(false)
        .resizable(false)
        .anchor(Align2::CENTER_CENTER, vec2(0.0, -80.0))
        .show(ctx, |ui| {
            // Escape owns the whole frame: no focused button or other control may act first.
            if esc {
                return;
            }
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            match &mut d {
                Dialog::NewTracks(tracks) => {
                    action = new_tracks_form(app, ui, tracks, enter);
                }
                Dialog::MidiPatch(picker) => (keep, action) = picker.form(app, ui, enter),
                Dialog::MidiProgram(program) => (keep, action) = program.form(app, ui, enter),
                Dialog::ScoreHandoff(form) => keep = form.form(app, ui, enter),
                #[cfg(not(target_arch = "wasm32"))]
                Dialog::ScorePrint(form) => keep = form.form(app, ui),
                Dialog::ExternalMidiMonitor(monitor) => (keep, action) = monitor.form(app, ui, enter),
                Dialog::SharedProjects(projects) => (keep, action) = projects.form(app, ui),
                Dialog::SharedProjectCheckpoints(checkpoints) => (keep, action) = checkpoints.form(app, ui),
                Dialog::SharedProjectTransfer(transfer) => (keep, action) = transfer.form(app, ui),
                Dialog::SharedProjectVersions(versions) => (keep, action) = versions.form(app, ui),
                Dialog::DuplicateTracks(tracks) => {
                    action = tracks.show(ui, enter).map(|params| ("track.duplicate".into(), params));
                }
                Dialog::DeleteFolderTracks(tracks) => {
                    draw_delete_folder_tracks(ui, tracks, &mut keep, &mut action);
                }
                Dialog::SessionLauncher => keep = session_launcher_form(app, ui),
                dialog @ Dialog::NewSession { .. } => {
                    action = new_session_form(app, ui, dialog, enter);
                }
                Dialog::DiskAllocation(allocation) => {
                    action = allocation.show(app, ui, enter).map(|params| ("setup.disk_allocation".into(), params));
                }
                Dialog::RecoverRecording(recovery) => {
                    record_to_replacement = recovery.show(app, ui, enter);
                }
                Dialog::MidiStudio(draft) => keep = draft.form(app, ui),
                Dialog::SessionCredits(draft) => {
                    action = draft.form(ui).map(|params| ("session.set_metadata".into(), params));
                }
                Dialog::RecoveredMedia { path, rows, missing_plugins } => {
                    show_recovered_media(ui, path, rows);
                    if ui.button(crate::localization::text("OK")).clicked() || enter {
                        keep = false;
                        if !missing_plugins.is_empty() {
                            app.dialogs.open_missing_plugins(&app.engine, std::mem::take(missing_plugins));
                        }
                    }
                }
                Dialog::MissingPlugins { plugins, path } => {
                    missing_plugin_rows(ui, plugins);
                    action = path_prompt_form(app, ui, "session.export_missing_plugins", path, "path", enter);
                }
                Dialog::MissingAudioFinder(finder) => action = finder.show(app, ui),
                Dialog::RelinkAudio { source, location, substitute } => {
                    action = relink_audio_form(app, ui, *source, location, *substitute, enter);
                }
                Dialog::SaveSessionTemplate { path, category, include_media } => {
                    action = save_template_form(app, ui, path, category, include_media, enter);
                }
                Dialog::AdmImport(draft) => action = draft.show(app, ui, enter),
                dialog @ Dialog::ImportSessionData { .. } => {
                    action = import_session_data_form(app, ui, dialog, enter);
                }
                dialog @ Dialog::SaveSessionCopy { .. } => {
                    action = save_session_copy_form(app, ui, dialog, enter);
                }
                Dialog::SessionText(report) => {
                    action = report.show(app, ui, enter);
                }
                dialog @ Dialog::Bounce { .. } => {
                    bounce_params = bounce_form(app, ui, dialog, enter);
                }
                Dialog::BounceResults(files) => keep = !bounce_sources::show_results(ui, files, enter),
                dialog @ Dialog::BounceMovie { .. } => {
                    action = movie_bounce_form(app, ui, dialog, enter);
                }
                Dialog::ExportClips { path, format, sample_rate, precision } => {
                    action =
                        export_clips_form(app, ui, path, format, sample_rate, precision, enter).map(|params| ("file.export_clips".into(), params));
                }
                Dialog::RenameTrack { id, name } => {
                    name_field(ui, name);
                    action = buttons(ui, "OK", enter).then(|| ("track.rename".into(), json!({"track": id.0, "name": name})));
                }
                Dialog::RenameBus { id, name } => {
                    name_field(ui, name);
                    if buttons_enabled(ui, "OK", enter, !name.trim().is_empty()) {
                        action = Some(("setup.io".into(), json!({"action": "rename_bus", "bus": id, "new_name": name})));
                    }
                }
                Dialog::EditAlternatePlaylist { track, index, original, rename } => {
                    action = alternate_playlist_form(ui, *track, *index, original, rename.as_mut(), enter);
                }
                Dialog::RenameClip { id, name } => {
                    name_field(ui, name);
                    action = buttons(ui, "OK", enter).then(|| ("clip.rename".into(), json!({"clip": id.0, "name": name})));
                }
                Dialog::CaptureClip { name } => {
                    name_field(ui, name);
                    action = buttons(ui, "Capture", enter).then(|| ("clip.capture".into(), json!({"name": name})));
                }
                Dialog::BatchTrackRename(rename) => {
                    action = rename.show(app.engine.session(), ui, enter).map(|params| ("track.rename_batch".into(), params));
                }
                Dialog::BatchRename(rename) => {
                    action = rename.show(ui, enter).map(|params| ("clip.rename_batch".into(), params));
                }
                Dialog::ClipGroupGain(group) => action = group.show(ui, enter),
                Dialog::NumberMarkers(numbering) => {
                    action = numbering.show(ui, app.engine.session(), enter).map(|params| ("markers.rename_batch".into(), params));
                }
                Dialog::RenameMarker { id, name } => {
                    name_field(ui, name);
                    action = buttons(ui, "OK", enter).then(|| ("markers.edit".into(), json!({"id": id.0, "rename": name})));
                }
                Dialog::ClearClips { clips, sources, message } => {
                    ui.set_max_width(340.0);
                    ui.label(message.as_str());
                    if buttons(ui, "Remove", enter) {
                        action = Some(("clip.clear".into(), json!({"clips": clips, "sources": sources, "with_clips": true})));
                    }
                }
                Dialog::Unloop { clips } => {
                    ui.set_max_width(340.0);
                    ui.label(crate::localization::text(
                        "Remove deletes the loop iterations and keeps the source clip. Flatten keeps each loop iteration as its own clip.",
                    ));
                    ui.separator();
                    ui.horizontal(|ui| {
                        if ui.button(crate::localization::text("Flatten")).clicked() {
                            action = Some(unloop_action(clips, false));
                        }
                        // A Flatten click in the same frame as Enter wins.
                        if buttons(ui, "Remove", enter && action.is_none()) {
                            action = Some(unloop_action(clips, true));
                        }
                    });
                }
                Dialog::SourceProperties(properties) => keep = !properties.show(app, ui, enter),
                Dialog::ElasticProperties(properties) => action = properties.show(app, ui, enter),
                Dialog::AudioMidiExtraction(extraction) => action = extraction.show(ui, enter),
                Dialog::FieldRecorderExpansion(expansion) => {
                    action = expansion.show(ui, enter).map(|params| ("clip.expand_field_recorder".into(), params));
                    keep = !ui.button(crate::localization::text("Cancel")).clicked();
                }
                Dialog::FieldRecorderTakes(takes) => {
                    action = takes.show(ui, enter).map(|params| ("clip.expand_field_recorder_takes".into(), params));
                    keep = !ui.button(crate::localization::text("Cancel")).clicked();
                }
                Dialog::FieldRecorderMatch(matches) => {
                    action = matches.show(ui, app.engine.session(), enter).map(|params| ("clip.replace_field_recorder_channel".into(), params));
                    keep = !ui.button(crate::localization::text("Cancel")).clicked();
                }

                Dialog::DisableElastic(track) => (keep, action) = elastic_timing::show(ui, *track),
                Dialog::TrackBounce { track, path, include_mix_controls } => {
                    if let Some(source) = app.engine.session().track(*track) {
                        ui.label(crate::localized_format!("Track: {}", source.name));
                    }
                    ui.checkbox(include_mix_controls, crate::localization::text("Include Volume, Pan and Mute"));
                    track_bounce_params = path_prompt_form(app, ui, "track.bounce", path, "path", enter).map(|(_, mut params)| {
                        params["track"] = json!(track);
                        params["include_mix_controls"] = json!(include_mix_controls);
                        params
                    });
                }
                Dialog::AdmExport { cmd, path, options } => {
                    action = options.form(app, ui, cmd, path, enter);
                }
                Dialog::PathPrompt { cmd, path, key, .. } => {
                    action = native_import_path_form(app, ui, cmd, path, key, enter);
                }
                Dialog::ImportCdTrack { path, number } => {
                    action = import_cd_track_form(app, ui, path, number, enter);
                }
                Dialog::ImportSlicedWave { command, path, source_bpm } => {
                    action = import_sliced_wave_form(app, ui, command, path, source_bpm, enter);
                }
                dialog @ Dialog::ImportMidi { .. } => {
                    action = import_midi_form(app, ui, dialog, enter);
                }
                Dialog::ImportVideo(form) => {
                    action = import_video_form(app, ui, form, enter);
                }
                Dialog::ExportMidi { path, single_track, .. } => {
                    crate::widgets::checkbox(ui, single_track, crate::localization::text("Single MIDI track (Format 0)"));
                    action = path_prompt_form(app, ui, "file.export_midi", path, "path", enter).map(|(cmd, mut params)| {
                        params["format"] = json!(u8::from(!*single_track));
                        (cmd, params)
                    });
                }
                Dialog::ExportAaf { path, render_fades, embedded, align_to_frames, .. } => {
                    action = aaf_export_form(app, ui, path, render_fades, embedded, align_to_frames, enter);
                }
                Dialog::TrackPreset { track, path, tags, include_members, recall } => {
                    ui.horizontal(|ui| {
                        let label = ui.label(crate::localization::text("Tags"));
                        ui.add(egui::TextEdit::singleline(tags).hint_text(crate::localization::text("Separate tags with commas")))
                            .labelled_by(label.id);
                    });
                    action = track_preset_form(app, ui, *track, path, include_members, recall, enter).map(|(cmd, mut params)| {
                        params["tags"] = json!(tags.split(',').collect::<Vec<_>>());
                        (cmd, params)
                    });
                }
                Dialog::ImportPresets(presets) => {
                    action = presets.show(app, ui, enter).map(|params| ("track.import_presets".into(), params));
                }
                Dialog::RecallPresetComponent { track, path, component } => {
                    if let Some(destination) = app.engine.session().track(*track) {
                        ui.label(crate::localized_format!("Track: {}", destination.name));
                    }
                    let command = match component {
                        PresetComponent::Inserts => "track.recall_preset_inserts",
                        PresetComponent::Sends => "track.recall_preset_sends",
                    };
                    action = path_prompt_form(app, ui, command, path, "path", enter).map(|(cmd, mut params)| {
                        params["track"] = json!(track);
                        (cmd, params)
                    });
                }
                Dialog::PresetReceiver { source, path } => {
                    action = path_prompt_form(app, ui, "track.preset_receiver", path, "path", enter).map(|(cmd, mut params)| {
                        params["track"] = json!(source);
                        (cmd, params)
                    });
                }
                Dialog::Number { cmd, key, value, suffix, .. } => {
                    ui.horizontal(|ui| {
                        let mut field = egui::DragValue::new(value).speed(0.1);
                        if matches!(cmd.as_str(), "edit.offset_crossfade_in" | "edit.offset_crossfade_out") {
                            field = field.range(0.0..=soundcraft_time::MAX_POSITION as f64).speed(1.0).max_decimals(0);
                        }
                        if cmd.as_str() == "clip.pitch_shift" {
                            field = field.range(-24.0..=24.0);
                        }
                        ui.add(field).accessible_name(crate::localized_format!("Value in {suffix}", suffix = suffix));
                        ui.label(suffix.as_str());
                    });
                    if buttons(ui, "OK", enter) {
                        let v = if key == "by_seconds" { json!({"by": {"seconds": value}}) } else { json!({key.as_str(): value}) };
                        action = Some((cmd.clone(), v));
                    }
                }
                Dialog::InputQuantize { enabled, grid, strength, swing } => {
                    ui.checkbox(enabled, crate::localization::text("Quantize recorded MIDI"));
                    for (label, field) in [
                        ("Input grid (ticks)", egui::DragValue::new(grid).range(1..=16 * soundcraft_time::TICKS_PER_QUARTER)),
                        ("Strength (%)", egui::DragValue::new(strength).range(0.0..=100.0)),
                        ("Swing (%)", egui::DragValue::new(swing).range(0.0..=100.0)),
                    ] {
                        ui.horizontal(|ui| {
                            let label = ui.label(crate::localization::text(label));
                            ui.add(field).labelled_by(label.id);
                        });
                    }
                    if buttons(ui, "OK", enter) {
                        action =
                            Some(("event.input_quantize".into(), json!({"enabled": enabled, "grid": grid, "strength": strength, "swing": swing})));
                    }
                }
                Dialog::Quantize { strength, releases, random } => {
                    ui.horizontal(|ui| {
                        ui.add(egui::DragValue::new(strength).range(0.0..=100.0).speed(0.1)).accessible_name(crate::localization::text("Value in %"));
                        ui.label("%");
                    });
                    ui.horizontal(|ui| {
                        ui.radio_value(releases, false, crate::localization::text("Note attacks"));
                        ui.radio_value(releases, true, crate::localization::text("Note releases"));
                    });
                    ui.horizontal(|ui| {
                        let label = ui.label(crate::localization::text("Randomize timing (% of half grid)"));
                        ui.add(egui::DragValue::new(random).range(0..=100)).labelled_by(label.id);
                    });
                    if buttons(ui, "OK", enter) {
                        let target = if *releases { "releases" } else { "starts" };
                        action = Some(("event.quantize".into(), json!({"strength": strength, "target": target, "random": random})));
                    }
                }
                dialog @ (Dialog::TempoChange { .. }
                | Dialog::TempoStretch { .. }
                | Dialog::MeterChange { .. }
                | Dialog::RenumberBars { .. }
                | Dialog::BeatAnchor { .. }
                | Dialog::MoveBeatAnchor { .. }
                | Dialog::KeyChange { .. }) => {
                    action = conductor_form(app, ui, dialog, enter);
                }
                Dialog::Spot(d) => {
                    crate::spot::fields(ui, app.engine.session(), d);
                    if buttons(ui, "OK", enter) {
                        keep = false;
                        action = d.command(app.engine.session());
                    }
                }
                Dialog::Fades { shape, adjust_existing_shape, preset_name } => {
                    let preset_enter = fades::preset_controls(ui, app, shape, adjust_existing_shape, preset_name, enter);
                    ui.checkbox(adjust_existing_shape, crate::localization::text("Adjust Existing Crossfade Shape"));
                    for s in soundcraft_model::FadeShape::ALL {
                        ui.radio_value(shape, s.label().to_lowercase(), crate::localization::text(s.label()));
                    }
                    if let Some(proposed) = soundcraft_model::FadeShape::from_id(shape) {
                        fades::audition_controls(ui, app, proposed, *adjust_existing_shape);
                        fades::waveform_preview(ui, &app.engine, proposed, *adjust_existing_shape);
                    }
                    if buttons(ui, "OK", enter && !preset_enter) {
                        action = Some(("edit.fades_create".into(), json!({"shape": shape, "adjust_existing_shape": adjust_existing_shape})));
                    }
                }
                Dialog::StripSilence { threshold, min_ms, pre_ms, post_ms } => {
                    let mut values = [*threshold, *min_ms, *pre_ms, *post_ms];
                    let (a, r) = strip_silence_form(ui, &mut values, &strip_names, enter);
                    [*threshold, *min_ms, *pre_ms, *post_ms] = values;
                    action = a.or(action.take());
                    rename_from = r.or(rename_from);
                }
                Dialog::StripSilenceRename { names, .. } => {
                    strip_name_fields(ui, names, STRIP_NAME_LABELS);
                    let cleared = ui.button(crate::localization::text("Clear")).clicked();
                    if cleared {
                        *names = StripNames::default();
                    }
                    // Enter on a focused Clear clicks it, and leaves the dialog open.
                    if buttons(ui, "OK", enter) && !cleared {
                        renamed = Some(names.clone());
                    }
                }
                Dialog::AutoRename { clips, names } => {
                    ui.label(crate::localization::text("Text for naming the clips that editing makes from the selected clips:"));
                    strip_name_fields(ui, names, AUTO_NAME_LABELS);
                    if buttons(ui, "OK", enter) {
                        action = Some(auto_rename_action(clips, names));
                    }
                }
                Dialog::CreateSendReturn { track, slot, name, mono } => {
                    name_field(ui, name);
                    ui.horizontal(|ui| {
                        ui.radio_value(mono, true, crate::localization::text("Mono"));
                        ui.radio_value(mono, false, crate::localization::text("Stereo"));
                    });
                    if buttons_enabled(ui, "Create", enter, !name.trim().is_empty()) {
                        let format = if *mono { "mono" } else { "stereo" };
                        let mut params = json!({"track": track, "slot": slot, "name": name.trim(), "format": format});
                        if app.engine.session().track(*track).and_then(|track| track.mixer.sends.get(*slot)).is_some_and(Option::is_none) {
                            params["level_db"] = json!(app.ui.sends_default.level_db());
                        }
                        action = Some(("mix.send_to_new_aux".into(), params));
                    }
                }
                Dialog::CopyToSends(copy) => {
                    action = copy_to_sends_form(ui, copy, enter);
                }
                Dialog::Group { id, name, key, edit, mix, playlists, follow_shared, preset_name, links, members } => {
                    ui.horizontal(|ui| {
                        ui.label(crate::localization::text("Name"));
                        crate::widgets::named_text_field(ui.text_edit_singleline(name), crate::localization::text("Name"));
                    });
                    let key_focus = ui
                        .horizontal(|ui| {
                            let label = crate::localization::text("Group Key");
                            ui.label(label);
                            let next = id.and_then(|id| app.engine.session().group(id)).map_or_else(
                                || soundcraft_engine::group_keys::GroupKey::next(app.engine.session()),
                                soundcraft_engine::group_keys::GroupKey::of,
                            );
                            let field = ui.add(egui::TextEdit::singleline(key).hint_text(next.to_string()).desired_width(58.0));
                            let focused = field.has_focus() || field.lost_focus();
                            crate::widgets::named_text_field(field, label);
                            focused
                        })
                        .inner;
                    let key_text = key.trim();
                    let key_valid = key_text.is_empty()
                        || key_text.parse::<soundcraft_engine::group_keys::GroupKey>().is_ok_and(|key| key.is_available(app.engine.session(), *id));
                    if !key_valid {
                        ui.label(crate::localization::text("Use an unused letter or a bank number followed by a letter"));
                    }
                    ui.horizontal(|ui| {
                        crate::widgets::checkbox(ui, edit, crate::localization::text("Edit group"));
                        crate::widgets::checkbox(ui, mix, crate::localization::text("Mix group"));
                    });
                    crate::widgets::checkbox(ui, playlists, crate::localization::text("Link playlist selection"));
                    ui.add_enabled_ui(*mix, |ui| {
                        crate::widgets::checkbox(ui, follow_shared, crate::localization::text("Follow Shared Group Links"));
                    });
                    let preset_name_focused =
                        ui.add_enabled_ui(*mix && !*follow_shared, |ui| group_link_presets::show(app, ui, preset_name, links)).inner;
                    ui.label(crate::localization::text("Tracks"));
                    egui::ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
                        for (_, n, on) in members.iter_mut() {
                            crate::widgets::checkbox(ui, on, n.as_str());
                        }
                    });
                    let ids: Vec<u64> = members.iter().filter(|m| m.2).map(|m| m.0).collect();
                    // Both commands reject an empty group, so don't offer an OK that can only fail.
                    if buttons_enabled(ui, "OK", enter && !preset_name_focused && !key_focus, !ids.is_empty() && key_valid) {
                        let mut params = links.command_params();
                        params["name"] = json!(name);
                        params["edit"] = json!(edit);
                        params["mix"] = json!(mix);
                        params["playlists"] = json!(playlists);
                        params["tracks"] = json!(ids);
                        params["follow_shared"] = json!(follow_shared);
                        if !key_text.is_empty() {
                            params["key"] = json!(key_text);
                        }
                        let cmd = match id {
                            Some(g) => {
                                params["group"] = json!(g.0);
                                "track.group_modify"
                            }
                            None => "track.group",
                        };
                        action = Some((cmd.into(), params));
                    }
                }
                Dialog::SharedGroupLinks(links) => {
                    group_link_presets::show_links(ui, links);
                    if buttons(ui, "OK", enter) {
                        action = Some(("track.group_shared_links".into(), links.command_params()));
                    }
                }
                dialog @ Dialog::Session { .. } => {
                    action = session_setup_form(app, ui, dialog, enter);
                }
                Dialog::Loop { by, count, length, format, start, filled, crossfade } => {
                    let s = app.engine.session();
                    ui.horizontal(|ui| {
                        let count_label = ui.radio_value(by, LoopBy::Count, crate::localization::text("Number of Loops"));
                        ui.add_enabled(*by == LoopBy::Count, egui::DragValue::new(count).range(1..=1000)).labelled_by(count_label.id);
                    });
                    ui.horizontal(|ui| {
                        let length_label = ui.radio_value(by, LoopBy::Length, crate::localization::text("Loop Length"));
                        ui.add_enabled(*by == LoopBy::Length, egui::TextEdit::singleline(length).desired_width(140.0)).labelled_by(length_label.id);
                        ui.label(crate::localization::text(format.label()));
                    });
                    ui.radio_value(by, LoopBy::Fill, crate::localization::text("Loop Until End of Session or Next Clip"));
                    if let Some(crossfade) = crossfade {
                        crossfade.show(ui);
                    }
                    let params = loop_params(s, *by, *count, length, *format, *start, filled).map(|mut params| {
                        if let Some(crossfade) = crossfade.as_ref().filter(|crossfade| crossfade.enabled) {
                            params["crossfade_ms"] = json!(crossfade.ms);
                            params["crossfade_shape"] = json!(crossfade.shape.label());
                        }
                        params
                    });
                    if buttons_enabled(ui, "OK", enter, params.is_some()) {
                        action = params.map(|p| ("clip.loop".into(), p));
                    }
                }
                Dialog::ScoreSetup { title, composer, bars_per_system, show_track_names, credits, paper, display_grid } => {
                    egui::Grid::new("score_setup").num_columns(2).spacing(vec2(10.0, 8.0)).show(ui, |ui| {
                        ui.label(crate::localization::text("Title"));
                        // The painted label is not an accesskit name; name the field itself.
                        crate::widgets::named_text_field(ui.text_edit_singleline(title), crate::localization::text("Score title"));
                        ui.end_row();
                        ui.label(crate::localization::text("Composer"));
                        crate::widgets::named_text_field(ui.text_edit_singleline(composer), crate::localization::text("Score composer"));
                        ui.end_row();
                        ui.label(crate::localization::text("Bars per system"));
                        ui.add(egui::DragValue::new(bars_per_system).range(1..=16)).accessible_name(crate::localization::text("Bars per system"));
                        ui.end_row();
                    });
                    *display_grid = crate::score_editor::written_grid_control(
                        ui,
                        crate::localization::text("Default score display grid"),
                        Some(*display_grid),
                        None,
                    )
                    .unwrap_or_default();
                    score_paper_controls(ui, paper);
                    crate::widgets::checkbox(ui, show_track_names, crate::localization::text("Show track names"));
                    crate::widgets::checkbox(ui, &mut credits.show_title, crate::localization::text("Show title in Score Editor"));
                    crate::widgets::checkbox(ui, &mut credits.show_composer, crate::localization::text("Show composer in Score Editor"));
                    if buttons(ui, "OK", enter) {
                        action = Some((
                            "file.score_setup".into(),
                            json!({
                                "title": title,
                                "composer": composer,
                                "bars_per_system": bars_per_system,
                                "display_grid": display_grid.id(),
                                "show_track_names": show_track_names,
                                "show_editor_title": credits.show_title,
                                "show_editor_composer": credits.show_composer,
                                "paper_size": paper.size.id(),
                                "orientation": paper.orientation.id(),
                                "margins_mm": {
                                    "top": paper.margins_mm.top, "bottom": paper.margins_mm.bottom,
                                    "left": paper.margins_mm.left, "right": paper.margins_mm.right
                                },
                                "staff_height_mm": paper.staff_height_mm,
                                "staff_gap_mm": paper.staff_gap_mm,
                                "system_gap_mm": paper.system_gap_mm,
                                "units": paper.display_unit.id()
                            }),
                        ));
                    }
                }
                Dialog::SaveChanges { then } => {
                    (action, save_first) = save_changes_form(ui, &app.engine.session().name, then, enter);
                }
            }
        });
    // Strip Silence keeps the values it shows, however it closes: Escape, Cancel or one of its actions.
    match &d {
        Dialog::StripSilence { threshold, min_ms, pre_ms, post_ms } => {
            app.dialogs.strip_values = StripValues([*threshold, *min_ms, *pre_ms, *post_ms])
        }
        Dialog::StripSilenceRename { strip, .. } => app.dialogs.strip_values = StripValues(*strip),
        _ => {}
    }
    if esc || ctx.memory(|m| m.data.get_temp::<bool>(egui::Id::unique("dlg_cancel")).unwrap_or(false)) {
        keep = false;
        action = None;
        bounce_params = None;
        record_to_replacement = false;
        save_first = None;
        app.dialogs.after_save = None;
        app.dialogs.pending_session = None;
        ctx.memory_mut(|m| m.data.remove::<bool>(egui::Id::unique("dlg_cancel")));
    }
    if let Some(strip) = rename_from
        && keep
    {
        d = Dialog::StripSilenceRename { strip, names: strip_names };
    }
    // OK, Cancel and Escape in Rename Selected Clips go back to Strip Silence; OK keeps the names.
    // Enter on a focused Cancel also presses OK, and `keep` is false then, so Cancel wins.
    let back = match &d {
        Dialog::StripSilenceRename { strip, .. } if !keep || renamed.is_some() => Some(*strip),
        _ => None,
    };
    if let Some([threshold, min_ms, pre_ms, post_ms]) = back {
        if let Some(names) = renamed
            && keep
        {
            app.dialogs.strip_names = names;
        }
        d = Dialog::StripSilence { threshold, min_ms, pre_ms, post_ms };
        keep = true;
    }
    if let Some(then) = save_first {
        keep = false;
        if !app.dialogs.open_for_command(&app.engine, "session.save") {
            action = Some(("session.save".into(), json!({})));
        }
        app.dialogs.after_save = Some(then);
    }
    if let Some(params) = track_bounce_params {
        keep = false;
        crate::bounce::start_track(app, &params);
    }
    if let Some(params) = bounce_params {
        keep = false;
        crate::bounce::start(app, &params);
    }
    if record_to_replacement && let Dialog::RecoverRecording(recovery) = &mut d {
        keep = recovery.record(app);
    }
    if let Some((cmd, params)) = &action
        && !confirmed
        && ask_to_save(app, cmd, params)
    {
        keep = false;
        action = None;
    }
    let saving = action.as_ref().is_some_and(|(cmd, _)| cmd.starts_with("session.save"));
    if let Some((cmd, params)) = action {
        keep = run_dialog_action(app, &d, &cmd, params);
    }
    if saving
        && let Some((then, params)) = app.dialogs.after_save.take()
        && !app.engine.is_dirty()
        && let Err(e) = run_then(app, &then, params)
    {
        app.ui.status = e;
    }
    if keep {
        app.dialogs.open = Some(d);
    }
    discard_unowned_fade_audition(app);
}

fn relink_audio_form(
    app: &mut SoundApp,
    ui: &mut egui::Ui,
    source: SourceId,
    location: &mut String,
    substitute: bool,
    enter: bool,
) -> Option<DialogCommand> {
    if let Some(file) = app.engine.session().source(source) {
        ui.label(&file.name);
    }
    let (command, field) = if substitute { ("file.substitute_missing_audio", "path") } else { ("file.relink_audio_identity", "dir") };
    path_prompt_form(app, ui, command, location, field, enter).map(|(cmd, mut params)| {
        params["source"] = json!(source);
        (cmd, params)
    })
}

fn import_cd_track_form(app: &mut SoundApp, ui: &mut egui::Ui, path: &mut String, number: &mut u8, enter: bool) -> Option<DialogCommand> {
    egui::ComboBox::from_label(crate::localization::text("CD track number")).selected_text(format!("{number:02}")).show_ui(ui, |ui| {
        egui::ScrollArea::vertical().max_height(200.0).show(ui, |ui| {
            for value in 1..=99 {
                ui.selectable_value(number, value, format!("{value:02}"));
            }
        });
    });
    path_prompt_form(app, ui, "file.import_cd_track", path, "path", enter).map(|(cmd, mut params)| {
        params["number"] = json!(number);
        (cmd, params)
    })
}

fn import_sliced_wave_form(
    app: &mut SoundApp,
    ui: &mut egui::Ui,
    command: &str,
    path: &mut String,
    source_bpm: &mut Option<f64>,
    enter: bool,
) -> Option<DialogCommand> {
    use crate::localization::text;
    ui.label(text(if command == "file.import_rex" { "Open a REX loop with native slices" } else { "Open a WAVE loop with slice cue points" }));
    let mut override_tempo = source_bpm.is_some();
    crate::widgets::checkbox(ui, &mut override_tempo, text("Set source tempo"));
    if override_tempo {
        ui.horizontal(|ui| {
            let label = ui.label(text("Source tempo"));
            ui.add(egui::DragValue::new(source_bpm.get_or_insert(120.)).range(5.0..=1000.0).suffix(text(" BPM"))).labelled_by(label.id);
        });
    } else {
        *source_bpm = None;
        ui.label(text("Use the file tempo when present, or preserve the original timing"));
    }
    path_prompt_form(app, ui, command, path, "path", enter).map(|(cmd, mut params)| {
        if let Some(tempo) = source_bpm {
            params["source_bpm"] = json!(tempo);
        }
        (cmd, params)
    })
}

fn import_midi_form(app: &mut SoundApp, ui: &mut egui::Ui, dialog: &mut Dialog, enter: bool) -> Option<DialogCommand> {
    let Dialog::ImportMidi { path, split_channels, track_kind, tempo_map, key_signatures, markers } = dialog else { return None };
    let choices = [
        ("instrument", crate::localization::text("Instrument tracks")),
        ("midi", crate::localization::text("MIDI tracks")),
        ("clip_list", crate::localization::text("Clip List only")),
    ];
    let current = choices.iter().find(|(value, _)| value == track_kind).map_or(choices[0].1, |(_, label)| *label);
    egui::ComboBox::from_label(crate::localization::text("Create tracks as")).selected_text(current).show_ui(ui, |ui| {
        for (value, label) in choices {
            ui.selectable_value(track_kind, value, label);
        }
    });
    crate::widgets::checkbox(ui, split_channels, crate::localization::text("Split format 0 by MIDI channel"));
    crate::widgets::checkbox(ui, tempo_map, crate::localization::text("Import tempo and meter"));
    crate::widgets::checkbox(ui, key_signatures, crate::localization::text("Import key signatures"));
    crate::widgets::checkbox(ui, markers, crate::localization::text("Import MIDI markers"));
    path_prompt_form(app, ui, "file.import_midi", path, "path", enter).map(|(cmd, mut params)| {
        params["split_channels"] = json!(split_channels);
        params["tempo_map"] = json!(tempo_map);
        params["key_signatures"] = json!(key_signatures);
        params["markers"] = json!(markers);
        params["track_kind"] = json!(track_kind);
        (cmd, params)
    })
}

#[derive(Debug, Clone, Default)]
pub struct ImportVideoForm {
    path: String,
    multiple: Vec<String>,
    gap_seconds: String,
    destination: Option<TrackId>,
    import_audio: bool,
    movie_timecode: bool,
    position: String,
    replace_playlist: bool,
}

fn import_video_form(app: &mut SoundApp, ui: &mut egui::Ui, form: &mut ImportVideoForm, enter: bool) -> Option<DialogCommand> {
    let ImportVideoForm { path, multiple, gap_seconds, destination, import_audio, movie_timecode, position, replace_playlist } = form;
    let text = crate::localization::text;
    ui.horizontal(|ui| {
        if multiple.is_empty() {
            let label = ui.label(text("Video file"));
            ui.add(egui::TextEdit::singleline(path).desired_width(300.0)).labelled_by(label.id);
        }
        if let Some(pick) = &app.services.pick_open_many {
            if ui.button(text("Browse…")).clicked() {
                let files = pick("file.import_video");
                match files.iter().map(|file| unicode(file).map(str::to_owned)).collect::<Result<Vec<_>, _>>() {
                    Ok(mut chosen) if chosen.len() == 1 => {
                        *path = chosen.remove(0);
                        multiple.clear();
                    }
                    Ok(chosen) if !chosen.is_empty() => *multiple = chosen,
                    Ok(_) => {}
                    Err(error) => app.ui.status = crate::localization::error_text(&error.to_string()),
                }
            }
        } else if let Some(pick) = &app.services.pick_open
            && ui.button(text("Browse…")).clicked()
            && let Some(file) = pick("file.import_video", &["mov", "mp4", "m4v", "mxf"])
        {
            match unicode(&file) {
                Ok(file) => *path = file.to_owned(),
                Err(error) => app.ui.status = crate::localization::error_text(&error.to_string()),
            }
        }
        if !multiple.is_empty() && ui.button(text("Clear list")).clicked() {
            multiple.clear();
        }
    });
    let gap = gap_seconds.trim().parse::<f64>().ok().filter(|&seconds| seconds.is_finite() && seconds >= 0.0);
    if !multiple.is_empty() {
        video_import_order(ui, multiple);
        ui.horizontal(|ui| {
            let label = ui.label(text("Gap between clips (seconds)"));
            ui.add(egui::TextEdit::singleline(gap_seconds).desired_width(85.0)).labelled_by(label.id);
        });
        if gap.is_none() {
            ui.label(text("Enter a nonnegative gap in seconds."));
        }
    }

    if multiple.is_empty() {
        crate::widgets::checkbox(ui, movie_timecode, text("Use embedded movie timecode"));
    }
    if !*movie_timecode || !multiple.is_empty() {
        ui.horizontal(|ui| {
            let label = ui.label(text("Timeline position"));
            ui.add(egui::TextEdit::singleline(position).hint_text(text("Project start")).desired_width(135.0)).labelled_by(label.id);
        });
    }

    let s = app.engine.session();
    let auto = text("Automatic");
    let selected = match destination {
        Some(id) => s.track(*id).map_or_else(|| text("Track unavailable").to_owned(), |track| track.name.clone()),
        None => auto.to_string(),
    };
    egui::ComboBox::from_label(text("Destination video track")).selected_text(selected).show_ui(ui, |ui| {
        ui.selectable_value(destination, None, auto);
        for track in s.tracks.iter().filter(|track| track.kind == soundcraft_model::TrackKind::Video) {
            ui.selectable_value(destination, Some(track.id), &track.name);
        }
    });
    if destination.is_some() {
        crate::widgets::checkbox(ui, replace_playlist, text("Replace active picture playlist"));
    }
    let replaces = *replace_playlist && destination.is_some();
    if replaces {
        ui.label(text("Imports picture only. Alternate playlists stay available."));
    } else {
        crate::widgets::checkbox(ui, import_audio, text("Include movie audio"));
    }
    let ready = (if multiple.is_empty() { !path.trim().is_empty() } else { gap.is_some() }) && destination.is_none_or(|id| s.track(id).is_some());
    if buttons_enabled(ui, "Import", enter, ready) {
        let mut params =
            if multiple.is_empty() { json!({"path": path}) } else { json!({"paths": multiple, "gap": {"seconds": gap.unwrap_or_default()}}) };
        if replaces {
            params["replace_playlist"] = json!(true);
        } else {
            params["import_audio"] = json!(import_audio);
        }
        if let Some(id) = destination {
            params["track"] = json!(id);
        }
        if multiple.is_empty() && *movie_timecode {
            params["movie_timecode"] = json!(true);
        } else if !position.trim().is_empty() {
            let value = position.trim();
            params["at"] = value.parse::<i64>().map_or_else(|_| json!(value), |samples| json!(samples));
        }
        return Some(("file.import_video".into(), params));
    }
    None
}

fn video_import_order(ui: &mut egui::Ui, paths: &mut [String]) {
    let text = crate::localization::text;
    let mut swap = None;
    egui::ScrollArea::vertical().max_height(150.0).show(ui, |ui| {
        for (index, path) in paths.iter().enumerate() {
            let name = std::path::Path::new(path).file_name().and_then(std::ffi::OsStr::to_str).unwrap_or(path);
            ui.push_id(index, |ui| {
                ui.horizontal(|ui| {
                    let label = ui.label(name).on_hover_text(path);
                    if ui.add_enabled(index > 0, egui::Button::new(text("Move earlier"))).labelled_by(label.id).clicked() {
                        swap = Some((index, index - 1));
                    }
                    if ui.add_enabled(index + 1 < paths.len(), egui::Button::new(text("Move later"))).labelled_by(label.id).clicked() {
                        swap = Some((index, index + 1));
                    }
                });
            });
        }
    });
    if let Some((from, to)) = swap {
        paths.swap(from, to);
    }
}

fn score_paper_controls(ui: &mut egui::Ui, paper: &mut ScorePaper) {
    let text = crate::localization::text;
    let paper_name = |size| {
        text(match size {
            ScorePaperSize::Automatic => "Automatic height",
            ScorePaperSize::A4 => "A4",
            ScorePaperSize::Letter => "Letter",
        })
    };
    let orientation_name = |orientation| {
        text(match orientation {
            ScoreOrientation::Portrait => "Portrait",
            ScoreOrientation::Landscape => "Landscape",
        })
    };
    ui.horizontal_wrapped(|ui| {
        egui::ComboBox::from_label(text("Score page size"))
            .selected_text(paper_name(paper.size))
            .show_ui(ui, |ui| {
                for size in [ScorePaperSize::Automatic, ScorePaperSize::A4, ScorePaperSize::Letter] {
                    ui.selectable_value(&mut paper.size, size, paper_name(size));
                }
            })
            .response
            .accessible_name(text("Score page size"));
        ui.add_enabled_ui(paper.size != ScorePaperSize::Automatic, |ui| {
            egui::ComboBox::from_label(text("Score page orientation"))
                .selected_text(orientation_name(paper.orientation))
                .show_ui(ui, |ui| {
                    for orientation in [ScoreOrientation::Portrait, ScoreOrientation::Landscape] {
                        ui.selectable_value(&mut paper.orientation, orientation, orientation_name(orientation));
                    }
                })
                .response
                .accessible_name(text("Score page orientation"));
        });
    });
    if paper.size != ScorePaperSize::Automatic {
        score_staff_and_margin_controls(ui, paper);
    }
}

fn score_staff_and_margin_controls(ui: &mut egui::Ui, paper: &mut ScorePaper) {
    let text = crate::localization::text;
    egui::Grid::new("score_print_measurements").num_columns(2).spacing(vec2(10.0, 8.0)).show(ui, |ui| {
        let label = text("Print measurement units");
        ui.label(label);
        let unit_name = |unit| {
            text(match unit {
                ScoreLengthUnit::Millimeters => "Millimeters",
                ScoreLengthUnit::Inches => "Inches",
            })
        };
        egui::ComboBox::from_id_salt("score_measurement_units")
            .selected_text(unit_name(paper.display_unit))
            .show_ui(ui, |ui| {
                for unit in [ScoreLengthUnit::Millimeters, ScoreLengthUnit::Inches] {
                    ui.selectable_value(&mut paper.display_unit, unit, unit_name(unit));
                }
            })
            .response
            .accessible_name(label);
        ui.end_row();
        let scale = paper.display_unit.millimeters_per_unit();
        for (label, mm) in [
            ("Staff height (0 fits page)", &mut paper.staff_height_mm),
            ("Staff spacing (0 uses default)", &mut paper.staff_gap_mm),
            ("System spacing (0 uses default)", &mut paper.system_gap_mm),
            ("Top print margin", &mut paper.margins_mm.top),
            ("Bottom print margin", &mut paper.margins_mm.bottom),
            ("Left print margin", &mut paper.margins_mm.left),
            ("Right print margin", &mut paper.margins_mm.right),
        ] {
            let label = text(label);
            ui.label(label);
            let mut shown = *mm / scale;
            if ui
                .add(
                    egui::DragValue::new(&mut shown)
                        .range(0.0..=f64::INFINITY)
                        .speed(0.1 / scale)
                        .fixed_decimals(3)
                        .suffix(format!(" {}", paper.display_unit.id())),
                )
                .accessible_name(label)
                .changed()
            {
                *mm = shown * scale;
            }
            ui.end_row();
        }
    });
}

fn session_setup_form(app: &SoundApp, ui: &mut egui::Ui, dialog: &mut Dialog, enter: bool) -> Option<DialogCommand> {
    let Dialog::Session { frame_rate, feet_frames_rate, bit_depth, recording_format, split_mono, pan_depth_db, meter_timing } = dialog else {
        return None;
    };
    ui.horizontal(|ui| {
        ui.label(crate::localization::text("Total mix delay"));
        let delay = app.meter_snapshot.output_delay_samples;
        let rate = app.engine.session().sample_rate.hz();
        let value =
            delay.map_or_else(|| crate::localization::text("Unavailable").to_owned(), |samples| app.ui.delay_time_mode.format_samples(samples, rate));
        ui.label(value);
    });
    crate::widgets::checkbox(ui, &mut meter_timing.busses, crate::localization::text("Align Bus Meters to Output"));
    crate::widgets::checkbox(ui, &mut meter_timing.inputs, crate::localization::text("Align Input Meters to Output"));
    if !app.meter_snapshot.inputs.is_empty() {
        egui::ScrollArea::vertical().id_salt("input_meter_levels").max_height(128.0).show(ui, |ui| {
            for (index, &peak) in app.meter_snapshot.inputs.iter().enumerate() {
                let label = crate::localized_format!("Hardware input {} level", index + 1);
                let peak = if app.meters_live() { peak } else { 0.0 };
                let value = crate::localized_format!("{} dBFS", crate::widgets::db_text(soundcraft_dsp::gain_to_db(peak)));
                ui.horizontal(|ui| {
                    ui.label(&label);
                    let meter = ui.add(egui::ProgressBar::new(crate::widgets::level_pos(peak)).text(&value));
                    meter.widget_info(|| {
                        let mut info = egui::WidgetInfo::labeled(egui::Role::Meter, true, &label);
                        info.current_text_value = Some(value.clone());
                        info
                    });
                });
            }
        });
    }
    egui::ComboBox::from_label(crate::localization::text("Timecode Rate")).selected_text(crate::localization::text(frame_rate.as_str())).show_ui(
        ui,
        |ui| {
            for r in soundcraft_time::FrameRate::ALL {
                ui.selectable_value(frame_rate, r.label().to_string(), crate::localization::text(r.label()));
            }
        },
    );
    let text = crate::localization::text;
    let label = |rate: Option<soundcraft_model::FeetFramesRate>| {
        rate.map_or_else(|| text("Follow timecode rate").to_owned(), |rate| crate::localized_format!("{rate} fps", rate = rate.id()))
    };
    egui::ComboBox::from_label(text("Feet+Frames rate")).selected_text(label(*feet_frames_rate)).show_ui(ui, |ui| {
        ui.selectable_value(feet_frames_rate, None, label(None));
        for rate in soundcraft_model::FeetFramesRate::ALL {
            ui.selectable_value(feet_frames_rate, Some(rate), label(Some(rate)));
        }
    });
    egui::ComboBox::from_label(crate::localization::text("Bit Depth")).selected_text(crate::localization::text(bit_depth.as_str())).show_ui(
        ui,
        |ui| {
            for b in ["16", "24", "32f"] {
                ui.selectable_value(bit_depth, b.to_string(), crate::localization::text(b));
            }
        },
    );
    let shown_depth = pan_depth_db.unwrap_or(-3.0);
    egui::ComboBox::from_label(crate::localization::text("Stereo pan depth")).selected_text(crate::localized_format!("{} dB", shown_depth)).show_ui(
        ui,
        |ui| {
            for depth in soundcraft_model::STEREO_PAN_DEPTHS {
                if ui.selectable_label(depth == shown_depth, crate::localized_format!("{} dB", depth)).clicked() {
                    *pan_depth_db = Some(depth);
                }
            }
        },
    );
    if !cfg!(target_arch = "wasm32") {
        recording_format_choice(ui, recording_format, false);
        crate::widgets::checkbox(ui, split_mono, crate::localization::text("Record multichannel takes as separate mono files"));
    }
    if buttons(ui, "OK", enter) {
        let mut params = json!({
            "frame_rate": frame_rate, "feet_frames_rate": feet_frames_rate.map(soundcraft_model::FeetFramesRate::id), "bit_depth": bit_depth, "recording_format": recording_format.label(), "split_mono": split_mono,
            "align_bus_meters": meter_timing.busses, "align_input_meters": meter_timing.inputs,
        });
        if let Some(depth) = pan_depth_db {
            params["stereo_pan_depth_db"] = json!(depth);
        }
        return Some(("setup.session".into(), params));
    }
    None
}

fn save_changes_form(ui: &mut egui::Ui, name: &str, then: &DialogCommand, enter: bool) -> (Option<DialogCommand>, Option<DialogCommand>) {
    let mut action = None;
    let mut save_first = None;
    let revert = then.0 == "session.revert";
    if revert || cfg!(target_arch = "wasm32") {
        let (question, ok) = if revert {
            (crate::localized_format!("Revert “{name}” to its last saved version?", name = name), "Revert")
        } else {
            (crate::localized_format!("Close “{name}” without saving?", name = name), "Don't Save")
        };
        ui.label(crate::localized_format!("{question} Your changes will be lost.", question = question));
        if buttons(ui, ok, false) {
            action = Some(then.clone());
        }
    } else {
        ui.label(crate::localized_format!("Save changes to “{name}” before closing?", name = name));
        ui.separator();
        ui.horizontal(|ui| {
            if ui.button(crate::localization::text("Don't Save")).clicked() {
                action = Some(then.clone());
            }
            if buttons(ui, "Save", enter) {
                save_first = Some(then.clone());
            }
        });
    }
    (action, save_first)
}

/// Runs the command accepted by a dialog. Returns whether its draft should remain open.
fn run_dialog_action(app: &mut SoundApp, dialog: &Dialog, cmd: &str, params: Value) -> bool {
    if cmd == "session.open_safe_mode" {
        let mut params = params;
        if let Some(object) = params.as_object_mut() {
            object.insert("safe_mode".into(), serde_json::Value::Bool(true));
        }
        return run_dialog_action(app, dialog, "session.open", params);
    }
    if cmd == "session.cloud_backup_enable" || cmd == "session.cloud_backup_disable" {
        let mut params = params;
        if let Some(object) = params.as_object_mut() {
            if let Some(path) = object.remove("path") {
                object.insert("root".into(), path);
            }
            object.insert("enabled".into(), serde_json::Value::Bool(cmd == "session.cloud_backup_enable"));
        }
        return run_dialog_action(app, dialog, "session.cloud_backup", params);
    }
    if cmd == "session.save_copy_sketch" {
        let mut params = params;
        if let Some(object) = params.as_object_mut() {
            object.insert("include_sketch".into(), serde_json::Value::Bool(true));
        }
        return run_dialog_action(app, dialog, "session.save_copy", params);
    }
    if cmd == "file.import_audio" {
        // Decoded in the background so a long file doesn't freeze the app (#597).
        crate::import::start(app, params);
    } else if cmd == "file.bounce_movie" {
        crate::bounce::start_movie(app, &params);
    } else {
        let recovering = cmd == "session.open" && params.get("recover_to").is_some();
        let result = if cmd == "session.open" { run_or_ask(app, cmd, params) } else { run_then(app, cmd, params) };
        match result {
            Ok(v) if cmd == "shared_project.restore_checkpoint" => shared_project_checkpoints::report(app, &v),
            Ok(v) if cmd == "shared_project.export_local" => {
                app.ui.status = crate::localized_format!("Exported standalone copy to {}", v["path"].as_str().unwrap_or_default());
            }
            Ok(v) if cmd == "shared_project.import_revision_tracks" => {
                let count = v["tracks"].as_array().map_or(0, Vec::len);
                app.ui.status = crate::localized_format!("Imported {} version track(s)", count);
            }
            Ok(_) if cmd == "setup.io_profile_export" => {
                app.ui.status = crate::localization::text("I/O profile exported.").into();
            }
            Ok(_) if cmd == "setup.io_profile_import" => {
                app.ui.status = crate::localization::text("I/O profile imported.").into();
            }
            Ok(v) if cmd == "file.export_clips" => {
                app.ui.status = crate::localized_format!("Exported {} clip(s) to {}", v["written"], v["dir"].as_str().unwrap_or_default());
            }
            Ok(v) if cmd == "mix.send_to_new_aux" && v["new_send"] == true => {
                if let (Some(track), Some(slot)) = (v["track"].as_u64(), v["slot"].as_u64().and_then(|slot| usize::try_from(slot).ok())) {
                    crate::mix_window::open_send_window(app, TrackId(track), slot);
                }
            }
            Ok(_) if cmd == "session.export_missing_plugins" => {
                app.ui.status = crate::localization::text("Missing plug-ins report exported").to_owned();
            }
            Ok(v) if matches!(cmd, "file.relink_audio_identity" | "file.confirm_audio_relink") => {
                app.ui.status = crate::localized_format!("Relinked audio to {}", v["path"].as_str().unwrap_or_default());
                if cmd == "file.confirm_audio_relink" {
                    return true;
                }
            }
            Ok(v) if cmd == "file.substitute_missing_audio" => {
                app.ui.status = crate::localized_format!("Substituted audio with {}", v["path"].as_str().unwrap_or_default());
            }
            Ok(v) if cmd == "session.save_copy" && v["source_frames_removed"].is_u64() => {
                let frames = v["source_frames_removed"].as_u64().unwrap_or_default();
                app.ui.status = crate::localized_format!("Saved a copy with {frames} audio frames removed", frames = frames);
            }
            Ok(v) if cmd == "event.tempo_stretch" => app.edit_layout.tempo_editor.follow_moved_events(&v),
            Ok(_) => {}
            Err(e) => {
                app.ui.status = e;
                return recovering
                    || matches!(cmd, "setup.io_profile_export" | "setup.io_profile_import")
                    || matches!(
                        dialog,
                        Dialog::NewSession { .. }
                            | Dialog::SharedProjects(_)
                            | Dialog::SharedProjectVersions(_)
                            | Dialog::SharedProjectCheckpoints(_)
                            | Dialog::SharedProjectTransfer(_)
                            | Dialog::SessionCredits(_)
                            | Dialog::SaveSessionTemplate { .. }
                            | Dialog::SaveSessionCopy { .. }
                            | Dialog::ImportVideo(_)
                            | Dialog::AdmImport(_)
                            | Dialog::AdmExport { .. }
                            | Dialog::SessionText(_)
                            | Dialog::CreateSendReturn { .. }
                            | Dialog::MissingPlugins { .. }
                            | Dialog::MissingAudioFinder(_)
                            | Dialog::RelinkAudio { .. }
                            | Dialog::FieldRecorderMatch(_)
                            | Dialog::FieldRecorderExpansion(_)
                            | Dialog::FieldRecorderTakes(_)
                            | Dialog::ScoreSetup { .. }
                            | Dialog::ElasticProperties(_)
                            | Dialog::AudioMidiExtraction(_)
                            | Dialog::DisableElastic(_)
                    );
            }
        }
    }
    false
}

/// Runs a dialog's command, or what `SaveChanges` carries on with.
fn run_then(app: &mut SoundApp, cmd: &str, params: Value) -> Result<Value, String> {
    if cmd == OPEN_PENDING {
        open_pending_session(app);
        return Ok(Value::Null);
    }
    app.run(cmd, params)
}

pub(crate) fn session_depth_label(depth: BitDepthSetting) -> &'static str {
    match depth {
        BitDepthSetting::Int16 => "16-bit",
        BitDepthSetting::Int24 => "24-bit",
        BitDepthSetting::Float32 => "32-bit float",
    }
}

fn session_depth_arg(depth: BitDepthSetting) -> &'static str {
    match depth {
        BitDepthSetting::Int16 => "16",
        BitDepthSetting::Int24 => "24",
        BitDepthSetting::Float32 => "32f",
    }
}

fn show_recovered_media(ui: &mut egui::Ui, path: &str, rows: &[(String, String, bool)]) {
    ui.label(path);
    egui::ScrollArea::vertical().max_height(340.0).show(ui, |ui| {
        egui::Grid::new("recovery_media_names").striped(true).show(ui, |ui| {
            ui.strong(crate::localization::text("Original media"));
            ui.strong(crate::localization::text("Recovered copy"));
            ui.strong(crate::localization::text("Name collision"));
            ui.end_row();
            for (original, copy, collision) in rows {
                ui.label(original);
                ui.label(copy);
                if *collision {
                    ui.label(crate::localization::text("Renamed"));
                } else {
                    ui.label("");
                }
                ui.end_row();
            }
        });
    });
}

fn recovery_folder_form(app: &mut SoundApp, ui: &mut egui::Ui) {
    crate::widgets::checkbox(ui, &mut app.dialogs.recover_media_names, crate::localization::text("Open a safe-named media copy"));
    if !app.dialogs.recover_media_names {
        return;
    }
    let label = ui.label(crate::localization::text("New recovery folder"));
    ui.add(egui::TextEdit::singleline(&mut app.dialogs.recovery_folder).desired_width(420.0)).labelled_by(label.id);
    if let Some(pick) = &app.services.pick_folder
        && ui.button(crate::localization::text("Choose recovery parent…")).clicked()
        && let Some(parent) = pick(std::path::Path::new(app.dialogs.recovery_folder.as_str()))
    {
        let folder = parent.join("Recovered Session");
        match unicode(&folder) {
            Ok(path) => app.dialogs.recovery_folder = path.to_owned(),
            Err(error) => app.ui.status = error.to_string(),
        }
    }
}

fn native_import_path_form(app: &mut SoundApp, ui: &mut egui::Ui, cmd: &str, path: &mut String, key: &str, enter: bool) -> Option<(String, Value)> {
    let opening = cmd == "session.open" && !cfg!(target_arch = "wasm32");
    if opening {
        recovery_folder_form(app, ui);
        ui.add_enabled_ui(!app.dialogs.recover_media_names, |ui| {
            crate::widgets::checkbox(
                ui,
                &mut app.dialogs.protect_session_writer,
                crate::localization::text("Protect synchronized session from another writer"),
            );
        });
    }
    let importing = cmd == "file.import_audio" && !cfg!(target_arch = "wasm32");
    if importing {
        crate::widgets::checkbox(ui, &mut app.dialogs.preserve_native_audio, crate::localization::text("Preserve original WAV or AIFF"));
        if app.dialogs.preserve_native_audio {
            ui.label(crate::localization::text("Use files at the session sample rate and keep them available until you save the session."));
        }
        ui.add_enabled_ui(!app.dialogs.preserve_native_audio, |ui| {
            crate::widgets::checkbox(ui, &mut app.dialogs.convert_import_bit_depth, crate::localization::text("Convert to session bit depth"));
            crate::widgets::checkbox(ui, &mut app.dialogs.reinterpret_import_rate, crate::localization::text("Interpret at session sample rate"));
        });
    }
    let reinterpret = importing && !app.dialogs.preserve_native_audio && app.dialogs.reinterpret_import_rate;
    if importing {
        if reinterpret {
            ui.small(crate::localization::text("Keep every decoded frame. Playback speed and pitch follow the session rate."));
        }
        ui.add_enabled_ui(!reinterpret, |ui| {
            crate::widgets::checkbox(ui, &mut app.dialogs.conform_loop_tempo, crate::localization::text("Conform tagged loops to session tempo"));
        });
        audio_resample_quality_form(ui, &mut app.dialogs.audio_resample_quality, !app.dialogs.preserve_native_audio && !reinterpret);
    }
    let offer_tempo = importing && app.engine.session().content_end() == 0;
    if offer_tempo {
        crate::widgets::checkbox(ui, &mut app.dialogs.adopt_loop_tempo, crate::localization::text("Use tagged loop tempo in an empty session"));
    }
    let importing_clip_group = cmd == "file.import_clip_groups";
    if importing_clip_group {
        crate::widgets::checkbox(ui, &mut app.dialogs.clip_group_list_only, crate::localization::text("Import into Clip List only"));
    }
    let exporting_clip_group = cmd == "file.export_clip_groups";
    if exporting_clip_group {
        crate::widgets::checkbox(ui, &mut app.dialogs.reference_clip_group_media, crate::localization::text("Reference existing media"));
    }
    path_prompt_form(app, ui, cmd, path, key, enter).map(|(cmd, mut params)| {
        if opening && app.dialogs.recover_media_names {
            params["recover_to"] = json!(app.dialogs.recovery_folder.trim());
        } else if opening && app.dialogs.protect_session_writer {
            params["writer_protection"] = json!(true);
        }
        if importing && app.dialogs.preserve_native_audio {
            params["preserve_native"] = json!(true);
        } else if importing && app.dialogs.convert_import_bit_depth {
            params["convert_bit_depth"] = json!(true);
        }
        if importing {
            params["resample_quality"] = json!(app.dialogs.audio_resample_quality.id());
        }
        if offer_tempo && app.dialogs.adopt_loop_tempo {
            params["adopt_loop_tempo"] = json!(true);
        }
        if reinterpret {
            params["reinterpret_sample_rate"] = json!(true);
        }
        if importing && !reinterpret && app.dialogs.conform_loop_tempo {
            params["conform_loop_tempo"] = json!(true);
        }
        if importing_clip_group && app.dialogs.clip_group_list_only {
            params["clip_list_only"] = json!(true);
        }
        if exporting_clip_group && app.dialogs.reference_clip_group_media {
            params["reference_media"] = json!(true);
        }
        (cmd, params)
    })
}

fn audio_resample_quality_form(ui: &mut egui::Ui, quality: &mut soundcraft_engine::io::ResampleQuality, enabled: bool) {
    use soundcraft_engine::io::ResampleQuality;
    let label = |value| {
        crate::localization::text(match value {
            ResampleQuality::High => "High quality",
            ResampleQuality::Fast => "Fast conversion",
        })
    };
    ui.add_enabled_ui(enabled, |ui| {
        egui::ComboBox::from_label(crate::localization::text("Sample rate conversion")).selected_text(label(*quality)).show_ui(ui, |ui| {
            for mode in [ResampleQuality::High, ResampleQuality::Fast] {
                ui.selectable_value(quality, mode, label(mode));
            }
        });
    });
}

fn conductor_form(app: &SoundApp, ui: &mut egui::Ui, dialog: &mut Dialog, enter: bool) -> Option<(String, Value)> {
    let mut action = None;
    match dialog {
        Dialog::TempoChange { at, bpm, unit } => {
            let previous = unit.quarter_ratio();
            egui::ComboBox::from_label(crate::localization::text("Beat unit")).selected_text(beat_unit_label(*unit)).show_ui(ui, |ui| {
                for value in BeatUnit::choices() {
                    ui.selectable_value(unit, value, beat_unit_label(value));
                }
            });
            let ratio = unit.quarter_ratio();
            if ratio != previous {
                *bpm *= previous / ratio;
            }
            ui.horizontal(|ui| {
                ui.add(egui::DragValue::new(bpm).speed(0.1).range(5.0 / ratio..=1000.0 / ratio))
                    .accessible_name(crate::localization::text("Tempo (BPM)"));
                ui.label(crate::localization::text("bpm"));
            });
            if buttons(ui, "OK", enter) {
                action = Some(tempo_change_action(*at, *bpm, *unit));
            }
        }
        Dialog::TempoStretch { ticks, seconds } => {
            let label = crate::localization::text("New span in seconds");
            let sr = app.engine.session().sample_rate;
            ui.horizontal(|ui| {
                ui.label(label);
                let limit = sr.seconds(soundcraft_engine::cmd::MAX_POSITION);
                ui.add(egui::DragValue::new(seconds).speed(0.05).range(1.0 / sr.as_f64()..=limit)).accessible_name(label);
            });
            if buttons(ui, "OK", enter) {
                action = Some(("event.tempo_stretch".into(), json!({"ticks": ticks, "length": {"seconds": seconds}})));
            }
        }
        Dialog::MeterChange { at, numerator, denominator, exact, click_unit } => {
            let text = crate::localization::text;
            ui.horizontal(|ui| {
                ui.label(text("Beats per measure"));
                ui.add(egui::DragValue::new(numerator).range(1..=64)).accessible_name(text("Beats per measure"));
            });
            egui::ComboBox::from_label(text("Beat denominator")).selected_text(denominator.to_string()).show_ui(ui, |ui| {
                for den in [1, 2, 4, 8, 16, 32, 64] {
                    ui.selectable_value(denominator, den, den.to_string());
                }
            });
            let meter_beat = text("Meter beat");
            let click_label = click_unit.map_or_else(|| meter_beat.into(), beat_unit_label);
            egui::ComboBox::from_label(text("Click interval")).selected_text(click_label).show_ui(ui, |ui| {
                ui.selectable_value(click_unit, None, meter_beat);
                for unit in BeatUnit::choices() {
                    ui.selectable_value(click_unit, Some(unit), beat_unit_label(unit));
                }
            });
            ui.checkbox(exact, text("Allow a partial measure"));
            if buttons(ui, "OK", enter) {
                let click_unit = click_unit.map_or_else(|| "meter_beat".into(), BeatUnit::id);
                action = Some((
                    "event.meter".into(),
                    json!({
                        "at": at, "numerator": numerator, "denominator": denominator, "exact": exact, "click_unit": click_unit,
                    }),
                ));
            }
        }
        Dialog::RenumberBars { at, bar } => {
            let text = crate::localization::text;
            ui.horizontal(|ui| {
                ui.label(text("New bar number"));
                let limit = soundcraft_engine::cmd::MAX_POSITION;
                ui.add(egui::DragValue::new(bar).range(-limit..=limit)).accessible_name(text("New bar number"));
            });
            if buttons(ui, "OK", enter) {
                action = Some(("event.renumber_bars".into(), json!({"at": at, "bar": bar})));
            }
        }
        Dialog::BeatAnchor { at, bar, beat, tick } => {
            let text = crate::localization::text;
            ui.label(crate::localized_format!("Audio sample {sample}", sample = at));
            ui.horizontal(|ui| {
                ui.label(text("Bar"));
                ui.add(egui::DragValue::new(bar).speed(0.05)).accessible_name(text("Bar"));
                ui.label(text("Beat"));
                ui.add(egui::DragValue::new(beat).range(1..=64)).accessible_name(text("Beat"));
                ui.label(text("Ticks"));
                ui.add(egui::DragValue::new(tick).range(0..=3840)).accessible_name(text("Ticks"));
            });
            if buttons(ui, "OK", enter) {
                action = Some(("event.identify_beat".into(), json!({"at": at, "bar": bar, "beat": beat, "tick": tick})));
            }
        }
        Dialog::MoveBeatAnchor { at, tick } => {
            let text = crate::localization::text;
            let s = app.engine.session();
            let beat = s.format_timeline_position(s.tempo.tick_to_samples(*tick, s.sample_rate), soundcraft_time::TimeFormat::BarsBeats);
            ui.label(crate::localized_format!("Beat anchor {beat}", beat = beat));
            ui.horizontal(|ui| {
                ui.label(text("Audio sample"));
                ui.add(egui::DragValue::new(at).range(0..=soundcraft_engine::cmd::MAX_POSITION)).accessible_name(text("Audio sample"));
            });
            if buttons(ui, "OK", enter) {
                action = Some(("event.beat_anchor_move".into(), json!({"at": at, "tick": tick})));
            }
        }
        Dialog::KeyChange { at, tonic, minor, pitch_edit } => {
            let text = crate::localization::text;
            ui.horizontal(|ui| {
                egui::ComboBox::from_label(text("Tonic")).selected_text(tonic.as_str()).show_ui(ui, |ui| {
                    for &root in KEY_TONICS {
                        ui.selectable_value(tonic, root.into(), root);
                    }
                });
                ui.radio_value(minor, false, text("Major"));
                ui.radio_value(minor, true, text("Minor"));
            });
            ui.radio_value(pitch_edit, KeyPitchEdit::None, text("Leave existing notes unchanged"));
            ui.radio_value(pitch_edit, KeyPitchEdit::Transpose, text("Transpose existing notes by scale degree"));
            ui.radio_value(pitch_edit, KeyPitchEdit::Constrain, text("Constrain existing notes to this key"));
            if buttons(ui, "OK", enter) {
                let mode = if *minor { "minor" } else { "major" };
                action = Some((
                    "event.add_key_change".into(),
                    json!({
                        "at": at, "key": format!("{tonic} {mode}"),
                        "constrain": *pitch_edit == KeyPitchEdit::Constrain,
                        "transpose": *pitch_edit == KeyPitchEdit::Transpose,
                    }),
                ));
            }
        }
        _ => {}
    }
    action
}

fn new_tracks_form(app: &mut SoundApp, ui: &mut egui::Ui, tracks: &mut new_tracks::NewTracks, enter: bool) -> Option<DialogCommand> {
    let language = if app.ui.english_automatic_names { crate::localization::Language::English } else { app.ui.language };
    tracks.set_naming_language(language);
    tracks.set_default_timebase(app.ui.new_tracks_tick_timebase);
    tracks.show(app, ui, enter)
}

fn session_launcher_form(app: &mut SoundApp, ui: &mut egui::Ui) -> bool {
    let text = crate::localization::text;
    ui.set_min_width(240.0);
    ui.vertical_centered_justified(|ui| {
        if ui.button(text("New Session…")).clicked() {
            !app.dialogs.open_for_command(&app.engine, "session.new")
        } else if ui.button(text("Open Session…")).clicked() {
            !app.dialogs.open_for_command(&app.engine, "session.open")
        } else {
            !ui.button(text("Close")).clicked()
        }
    })
    .inner
}

fn new_session_form(app: &mut SoundApp, ui: &mut egui::Ui, dialog: &mut Dialog, enter: bool) -> Option<(String, Value)> {
    let Dialog::NewSession {
        name,
        sample_rate,
        bit_depth,
        recording_format,
        split_mono,
        demo,
        location,
        template_path,
        template_category,
        io_profile,
    } = dialog
    else {
        return None;
    };
    ui.horizontal(|ui| {
        ui.label(crate::localization::text("Name"));
        crate::widgets::named_text_field(ui.text_edit_singleline(name), crate::localization::text("Name"));
    });
    if !cfg!(target_arch = "wasm32") {
        session_templates::choose(app, ui, template_path, template_category);
    }
    let saved_template = !template_path.trim().is_empty();
    ui.add_enabled_ui(!saved_template && !*demo, |ui| {
        let rate = if *demo { soundcraft_time::SampleRate::HZ_48000.hz() } else { *sample_rate };
        let selected = if saved_template { crate::localization::text("From template").into() } else { format!("{rate} Hz") };
        egui::ComboBox::from_label(crate::localization::text("Sample Rate")).selected_text(selected).show_ui(ui, |ui| {
            for r in soundcraft_time::SampleRate::COMMON {
                ui.selectable_value(sample_rate, r, format!("{r} Hz"));
            }
        });
    });
    ui.add_enabled_ui(!saved_template, |ui| {
        let selected = if saved_template { "From template" } else { session_depth_label(*bit_depth) };
        egui::ComboBox::from_label(crate::localization::text("Bit Depth")).selected_text(crate::localization::text(selected)).show_ui(ui, |ui| {
            for depth in [BitDepthSetting::Int16, BitDepthSetting::Int24, BitDepthSetting::Float32] {
                ui.selectable_value(bit_depth, depth, crate::localization::text(session_depth_label(depth)));
            }
        });
    });
    if !cfg!(target_arch = "wasm32") {
        recording_format_choice(ui, recording_format, saved_template);
        ui.add_enabled_ui(!saved_template, |ui| {
            crate::widgets::checkbox(ui, split_mono, crate::localization::text("Record multichannel takes as separate mono files"));
        });
        new_session_io_profile(app, ui, io_profile);
        new_session_location(app, ui, location);
    }
    if saved_template {
        *demo = false;
    }
    ui.add_enabled_ui(!saved_template, |ui| crate::widgets::checkbox(ui, demo, crate::localization::text("Start from the demo session")));
    if buttons(ui, "Create", enter) {
        let depth = session_depth_arg(*bit_depth);
        let mut params = json!({"name": name, "sample_rate": sample_rate, "bit_depth": depth, "template": if *demo { "demo" } else { "blank" }});
        if saved_template {
            params["template_path"] = json!(template_path.trim());
        } else {
            params["recording_format"] = json!(recording_format.label());
            params["split_mono"] = json!(split_mono);
        }
        if !location.trim().is_empty() {
            params["location"] = json!(location.trim());
        }
        if !io_profile.trim().is_empty() {
            params["io_profile"] = json!(io_profile.trim());
        }
        return Some(("session.new".into(), params));
    }
    None
}

fn aaf_export_form(
    app: &mut SoundApp,
    ui: &mut egui::Ui,
    path: &mut String,
    render_fades: &mut bool,
    embedded: &mut bool,
    align_to_frames: &mut bool,
    enter: bool,
) -> Option<(String, Value)> {
    crate::widgets::checkbox(ui, embedded, crate::localization::text("Embed audio in the AAF"));
    let fades = if *embedded {
        crate::localization::text("Render fades to embedded audio")
    } else {
        crate::localization::text("Render fades to linked audio")
    };
    crate::widgets::checkbox(ui, render_fades, fades);
    crate::widgets::checkbox(ui, align_to_frames, crate::localization::text("Align edits to picture frames"));
    path_prompt_form(app, ui, "file.export_aaf", path, "path", enter).map(|(cmd, mut params)| {
        params["render_fades"] = json!(render_fades);
        params["align_to_frames"] = json!(align_to_frames);
        if *embedded {
            params["media"] = json!("embedded");
        }
        (cmd, params)
    })
}

fn save_template_form(
    app: &mut SoundApp,
    ui: &mut egui::Ui,
    path: &mut String,
    category: &mut String,
    include_media: &mut bool,
    enter: bool,
) -> Option<(String, Value)> {
    if !cfg!(target_arch = "wasm32") {
        session_templates::category_control(app, ui, category);
        crate::widgets::checkbox(ui, include_media, crate::localization::text("Include audio, MIDI and picture"));
    }
    path_prompt_form(app, ui, "session.save_template", path, "path", enter).map(|(cmd, mut params)| {
        params["include_media"] = json!(include_media);
        if category.trim().is_empty() {
            (cmd, params)
        } else {
            params["category"] = json!(category.trim());
            ("ui.save_session_template".into(), params)
        }
    })
}

fn save_session_copy_form(app: &mut SoundApp, ui: &mut egui::Ui, dialog: &mut Dialog, enter: bool) -> Option<(String, Value)> {
    let Dialog::SaveSessionCopy {
        path,
        selected_range,
        active_playlists_only,
        compact_audio,
        compact_handles_ms,
        omit_elastic_renders,
        include_picture,
        preserve_folders,
        convert_audio,
        audio_format,
        sample_rate,
        bit_depth,
        dither,
    } = dialog
    else {
        return None;
    };
    let selection = app.engine.session().edit.selection;
    if !cfg!(target_arch = "wasm32") {
        if selection.is_empty() {
            *selected_range = false;
        }
        ui.add_enabled_ui(!selection.is_empty(), |ui| {
            crate::widgets::checkbox(ui, selected_range, crate::localization::text("Copy only the selected timeline range"));
        })
        .response
        .on_disabled_hover_text(crate::localization::text("Select a timeline range to enable this option."));
        crate::widgets::checkbox(ui, active_playlists_only, crate::localization::text("Copy only active playlists"));
        crate::widgets::checkbox(ui, compact_audio, crate::localization::text("Compact audio in the copy"));
        ui.add_enabled_ui(*compact_audio, |ui| {
            ui.horizontal(|ui| {
                let label = ui.label(crate::localization::text("Trim handles (ms)"));
                ui.add(egui::DragValue::new(compact_handles_ms).range(0.0..=f64::MAX)).labelled_by(label.id);
            });
        });
        let mut pictures = *selected_range || *include_picture;
        ui.add_enabled_ui(!*selected_range, |ui| {
            if crate::widgets::checkbox(ui, &mut pictures, crate::localization::text("Include linked picture files")).changed() {
                *include_picture = pictures;
            }
        });
        crate::widgets::checkbox(ui, preserve_folders, crate::localization::text("Preserve audio source folders"));
        output_rate_form(ui, app.engine.session().sample_rate, EncodeFormat::Wav, sample_rate);
        crate::widgets::checkbox(ui, convert_audio, crate::localization::text("Convert audio files"));
        let compatible_rate = sample_rate.is_none_or(|rate| rate == app.engine.session().sample_rate.hz());
        ui.add_enabled_ui(!*convert_audio && compatible_rate, |ui| {
            crate::widgets::checkbox(ui, omit_elastic_renders, crate::localization::text("Omit regenerable Elastic audio"));
        });
        ui.add_enabled_ui(*convert_audio, |ui| {
            egui::ComboBox::from_label(crate::localization::text("Audio format")).selected_text(audio_format.container().name()).show_ui(ui, |ui| {
                for format in [EncodeFormat::Wav, EncodeFormat::Aiff] {
                    ui.selectable_value(audio_format, format, format.container().name());
                }
            });
            egui::ComboBox::from_label(crate::localization::text("Bit Depth"))
                .selected_text(crate::localization::text(session_depth_label(*bit_depth)))
                .show_ui(ui, |ui| {
                    for depth in [BitDepthSetting::Int16, BitDepthSetting::Int24, BitDepthSetting::Float32] {
                        ui.selectable_value(bit_depth, depth, crate::localization::text(session_depth_label(depth)));
                    }
                });
            let integer = *bit_depth != BitDepthSetting::Float32;
            let mut apply_dither = integer && *dither;
            ui.add_enabled_ui(integer, |ui| {
                if crate::widgets::checkbox(ui, &mut apply_dither, crate::localization::text("Dither integer audio")).changed() {
                    *dither = apply_dither;
                }
            });
        });
    }
    path_prompt_form(app, ui, "session.save_copy", path, "path", enter).map(|(cmd, mut params)| {
        params["active_playlists_only"] = json!(active_playlists_only);
        if *compact_audio {
            params["compact_handles_ms"] = json!(compact_handles_ms);
        }
        if *omit_elastic_renders && !*convert_audio && sample_rate.is_none_or(|rate| rate == app.engine.session().sample_rate.hz()) {
            params["omit_elastic_renders"] = json!(true);
        }
        params["include_picture"] = json!(include_picture);
        params["preserve_folders"] = json!(preserve_folders);
        if let Some(rate) = sample_rate {
            params["sample_rate"] = json!(rate);
        }
        if *selected_range {
            params["start"] = json!(selection.start);
            params["end"] = json!(selection.end);
        }
        if *convert_audio {
            params["format"] = json!(audio_format.extension());
            params["bit_depth"] = json!(session_depth_arg(*bit_depth));
            params["dither"] = json!(*bit_depth != BitDepthSetting::Float32 && *dither);
        }
        (cmd, params)
    })
}

fn movie_bounce_form(app: &mut SoundApp, ui: &mut egui::Ui, dialog: &mut Dialog, enter: bool) -> Option<DialogCommand> {
    let Dialog::BounceMovie { path, picture, source_picture, burn_timecode, picture_codec, picture_bitrate, color_space, timecode, audio, sources } =
        dialog
    else {
        return None;
    };
    use soundcraft_engine::io::MovieAudioCodec;
    let name = |codec| {
        crate::localization::text(match codec {
            MovieAudioCodec::Pcm => "PCM (16-bit)",
            MovieAudioCodec::Aac => "AAC",
        })
    };
    egui::ComboBox::from_label(crate::localization::text("Movie audio codec")).selected_text(name(*audio)).show_ui(ui, |ui| {
        ui.selectable_value(audio, MovieAudioCodec::Pcm, name(MovieAudioCodec::Pcm));
        ui.selectable_value(audio, MovieAudioCodec::Aac, name(MovieAudioCodec::Aac));
    });
    crate::widgets::checkbox(ui, picture, crate::localization::text("Include picture"));
    ui.add_enabled(*picture && !*burn_timecode, egui::Checkbox::new(source_picture, crate::localization::text("Use source picture packets")));
    ui.add_enabled(*picture && !*source_picture, egui::Checkbox::new(burn_timecode, crate::localization::text("Burn timecode into picture")));
    ui.add_enabled(*picture, egui::Checkbox::new(timecode, crate::localization::text("Include timecode track")));
    let render_picture = *picture && !*source_picture;
    if render_picture {
        movie_picture_codec_form(ui, picture_codec, picture_bitrate);
        if *picture_codec == soundcraft_engine::io::MoviePictureCodec::H264 {
            movie_color_space_form(ui, color_space);
        }
    }
    movie_audio_sources(ui, app.engine.session(), sources);
    path_prompt_form(app, ui, "file.bounce_movie", path, "path", enter).map(|(cmd, mut params)| {
        params["picture"] = json!(picture);
        params["source_picture"] = json!(*picture && *source_picture);
        params["burn_timecode"] = json!(*picture && *burn_timecode);
        params["sources"] = json!(sources);
        if render_picture {
            params["picture_codec"] = json!(picture_codec.id());
            if *picture_codec == soundcraft_engine::io::MoviePictureCodec::H264 {
                params["picture_bitrate"] = json!(picture_bitrate);
                params["color_space"] = json!(color_space.id());
            }
        }
        params["timecode"] = json!(timecode);
        params["audio"] = json!(audio.id());
        (cmd, params)
    })
}

fn movie_color_space_form(ui: &mut egui::Ui, color_space: &mut soundcraft_engine::io::MovieColorSpace) {
    use soundcraft_engine::io::MovieColorSpace;
    let text = crate::localization::text;
    let name = |space| {
        text(match space {
            MovieColorSpace::Rec709Limited => "Rec.709 limited range",
            MovieColorSpace::Rec709Full => "Rec.709 full range",
        })
    };
    egui::ComboBox::from_label(text("Video color space")).selected_text(name(*color_space)).show_ui(ui, |ui| {
        for space in [MovieColorSpace::Rec709Limited, MovieColorSpace::Rec709Full] {
            ui.selectable_value(color_space, space, name(space));
        }
    });
}

fn movie_picture_codec_form(ui: &mut egui::Ui, codec: &mut soundcraft_engine::io::MoviePictureCodec, bitrate: &mut Option<u32>) {
    use soundcraft_engine::io::{MOVIE_BITRATE_RANGE, MoviePictureCodec};
    let text = crate::localization::text;
    let name = |codec| {
        text(match codec {
            MoviePictureCodec::Mjpeg => "Motion JPEG",
            MoviePictureCodec::H264 => "H.264",
        })
    };
    egui::ComboBox::from_label(text("Picture codec")).selected_text(name(*codec)).show_ui(ui, |ui| {
        ui.selectable_value(codec, MoviePictureCodec::Mjpeg, name(MoviePictureCodec::Mjpeg));
        ui.selectable_value(codec, MoviePictureCodec::H264, name(MoviePictureCodec::H264));
    });
    if *codec == MoviePictureCodec::H264 {
        let mut target = bitrate.is_some();
        egui::ComboBox::from_label(text("Picture bitrate mode"))
            .selected_text(text(if target { "Target bitrate" } else { "Constant quality" }))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut target, false, text("Constant quality"));
                ui.selectable_value(&mut target, true, text("Target bitrate"));
            });
        if target {
            let rate = bitrate.get_or_insert(8_000);
            let label = ui.label(text("Target (kbit/s)"));
            ui.add(egui::DragValue::new(rate).range(MOVIE_BITRATE_RANGE)).labelled_by(label.id);
        } else {
            *bitrate = None;
        }
    }
}

fn bounce_form(app: &mut SoundApp, ui: &mut egui::Ui, dialog: &mut Dialog, enter: bool) -> Option<Value> {
    let Dialog::Bounce {
        path,
        default_folder,
        source,
        named_sources,
        interleave_stems,
        format,
        aac_rate,
        mp3_rate,
        bit_depth,
        sample_rate,
        preset_name,
        sum_mono,
        pad_to_frame,
        import_back,
        normalize,
        realtime,
        dither,
        companion_mp3,
    } = dialog
    else {
        return None;
    };
    bounce_file_row(app, ui, path, format);
    if !cfg!(target_arch = "wasm32") && app.engine.path.is_some() {
        bounce_default_folder_form(app, ui, path, default_folder, *format);
    }
    if !cfg!(target_arch = "wasm32") {
        let label = crate::localization::text("Real-time bounce");
        crate::widgets::checkbox(ui, realtime, label).on_hover_text(crate::localization::text(
            "Processes the mix at playback speed. Real-time bounce does not use two-pass normalization or packed stems.",
        ));
        if *realtime {
            *interleave_stems = false;
            *normalize = false;
        }
    }
    let have_source = bounce_sources::source_controls(ui, app.engine.session(), source, named_sources, *interleave_stems);
    ui.horizontal(|ui| {
        encode_format_form(ui, format);
        ui.add_enabled_ui(!format.is_lossy(), |ui| {
            egui::ComboBox::from_label(crate::localization::text("Bit Depth")).selected_text(format!("{bit_depth}-bit")).show_ui(ui, |ui| {
                for b in ["16", "24", "32f"] {
                    ui.selectable_value(bit_depth, b.to_string(), crate::localized_format!("{b}-bit", b = b));
                }
            });
        });
    });
    let offer_pack = !*realtime && *format == EncodeFormat::Wav && named_sources.len() >= 2;
    let mut packed = offer_pack && *interleave_stems;
    if !named_sources.is_empty() {
        ui.add_enabled_ui(offer_pack, |ui| {
            crate::widgets::checkbox(ui, &mut packed, crate::localization::text("Pack stems into one Broadcast Wave"));
        });
    }
    let valid_rate = output_rate_form(ui, app.engine.session().sample_rate, *format, sample_rate);
    let destination_rate = sample_rate.unwrap_or(app.engine.session().sample_rate.hz());
    let valid_bitrate = match format {
        EncodeFormat::Aac => lossy_bounce_rate_form(ui, aac_rate, *format, destination_rate),
        EncodeFormat::Mp3 => lossy_bounce_rate_form(ui, mp3_rate, *format, destination_rate),
        _ => true,
    };
    let valid_rate = valid_rate && valid_bitrate;
    ui.add_enabled_ui(!packed, |ui| {
        crate::widgets::checkbox(ui, sum_mono, crate::localization::text("Sum to mono"))
            .on_hover_text(crate::localization::text("Averages left and right into one channel. Surround sources are folded to stereo first."));
    });
    crate::widgets::checkbox(ui, pad_to_frame, crate::localization::text("Pad to picture frames"))
        .on_hover_text(crate::localization::text("Adds silence from the surrounding session timecode frame edges to the bounce range."));
    ui.add_enabled_ui(!*realtime, |ui| {
        crate::widgets::checkbox(ui, normalize, crate::localization::text("Normalize to -0.1 dBFS"));
    });
    if !cfg!(target_arch = "wasm32") {
        crate::widgets::checkbox(ui, import_back, crate::localization::text("Import bounce into session"))
            .on_hover_text(crate::localization::text("Places the delivered audio on a new track at the bounce start."));
    }
    // 32-bit float keeps every sample as it is: there is nothing to dither.
    ui.add_enabled_ui(!format.is_lossy() && bit_depth.as_str() != "32f", |ui| {
        crate::widgets::checkbox(ui, dither, crate::localization::text("Dither (TPDF)")).on_hover_text(crate::localization::text(
            "Adds ±1 LSB triangular dither when writing 16- or 24-bit files. Leave it off when the master chain already dithers.",
        ));
    });
    let can_make_mp3 = !packed && supports_companion_mp3(*format);
    let mut deliver_mp3 = can_make_mp3 && *companion_mp3;
    ui.add_enabled_ui(can_make_mp3, |ui| {
        crate::widgets::checkbox(ui, &mut deliver_mp3, crate::localization::text("Create companion MP3"));
    });
    ui.label(
        egui::RichText::new(crate::localization::text("Bounces the edit selection, or the whole session when nothing is selected."))
            .small()
            .color(Tokens::current().text_dim),
    );
    let mut draft = BouncePreset {
        format: format.extension().into(),
        aac_rate: if *format == EncodeFormat::Aac { *aac_rate } else { AacBounceRate::default() },
        mp3_rate: if *format == EncodeFormat::Mp3 { *mp3_rate } else { Mp3BounceRate::default() },
        source: *source,
        sources: named_sources.clone(),
        interleave_stems: packed,
        bit_depth: bit_depth.clone(),
        sample_rate: *sample_rate,
        sum_mono: !packed && *sum_mono,
        pad_to_frame: *pad_to_frame,
        import_back: *import_back,
        normalize: *normalize,
        realtime: *realtime,
        dither: *dither,
        companion_mp3: deliver_mp3,
    };
    let preset_enter = bounce_presets::controls(ui, app, &mut draft, preset_name, have_source && valid_rate, enter);
    *source = draft.source;
    named_sources.clone_from(&draft.sources);
    *interleave_stems = draft.interleave_stems;
    *format = craft_audio::encode_format_for(&draft.format).unwrap_or(*format);
    *aac_rate = draft.aac_rate;
    *mp3_rate = draft.mp3_rate;
    bit_depth.clone_from(&draft.bit_depth);
    *sample_rate = draft.sample_rate;
    *sum_mono = draft.sum_mono;
    *pad_to_frame = draft.pad_to_frame;
    *import_back = draft.import_back;
    *normalize = draft.normalize;
    *realtime = draft.realtime;
    *dither = draft.dither;
    *companion_mp3 = draft.companion_mp3;
    if buttons_enabled(ui, "Bounce", enter && !preset_enter, have_source && valid_rate) {
        let p = bounce_path(path, *format);
        let mut params = draft.params();
        params["path"] = json!(p.to_string_lossy());
        return Some(params);
    }
    None
}

fn lossy_bounce_rate_form(ui: &mut egui::Ui, rate: &mut AacBounceRate, format: EncodeFormat, sample_rate: u32) -> bool {
    use crate::localization::text;
    let mp3 = format == EncodeFormat::Mp3;
    let values = if mp3 { craft_audio::mp3::bitrates(sample_rate) } else { &[32, 48, 64, 80, 96, 112, 128, 160, 192, 224, 256, 288, 320, 384] };
    let label = |mode| match mode {
        AacBounceRate::Default => text("Encoder default"),
        AacBounceRate::Constant { .. } => text("Constant bitrate"),
        AacBounceRate::Quality { .. } => text(if mp3 { "Quality preset" } else { "Quality-based VBR" }),
    };
    let mode_label = text(if mp3 { "MP3 Rate Control" } else { "AAC Rate Control" });
    egui::ComboBox::from_label(mode_label).selected_text(label(*rate)).show_ui(ui, |ui| {
        for choice in [AacBounceRate::Default, AacBounceRate::Constant { kbps: 128 }, AacBounceRate::Quality { percent: 60 }] {
            let current = std::mem::discriminant(rate) == std::mem::discriminant(&choice);
            if ui.selectable_label(current, label(choice)).clicked() && !current {
                *rate = choice;
            }
        }
    });
    match rate {
        AacBounceRate::Constant { kbps } => {
            let bitrate_label = text(if mp3 { "MP3 Bitrate" } else { "AAC Bitrate" });
            egui::ComboBox::from_label(bitrate_label).selected_text(crate::localized_format!("{rate} kbit/s", rate = *kbps)).show_ui(ui, |ui| {
                for &choice in values {
                    ui.selectable_value(kbps, choice, crate::localized_format!("{rate} kbit/s", rate = choice));
                }
            });
        }
        AacBounceRate::Quality { percent } => {
            let mut value = f64::from(*percent);
            let quality_label = text(if mp3 { "MP3 Quality" } else { "AAC Quality" });
            crate::widgets::FineSlider::new(&mut value, 0.0..=100.0).text(quality_label).default_value(60.0).show(ui);
            *percent = value.round() as u8;
            if mp3 && let Some(kbps) = rate.mp3_kbps(sample_rate) {
                ui.label(crate::localized_format!("{rate} kbit/s CBR", rate = kbps));
            }
        }
        AacBounceRate::Default => {}
    }
    let valid = !mp3 || *rate == AacBounceRate::Default || rate.mp3_kbps(sample_rate).is_some();
    if !valid {
        ui.label(text("Choose a bitrate compatible with the MP3 sample rate."));
    }
    valid
}

fn output_rate_form(ui: &mut egui::Ui, session_rate: soundcraft_time::SampleRate, format: EncodeFormat, chosen: &mut Option<u32>) -> bool {
    const PCM_RATES: &[u32] = &[8_000, 16_000, 22_050, 24_000, 32_000, 44_100, 48_000, 88_200, 96_000, 176_400, 192_000, 352_800, 384_000];
    let source = session_rate.hz();
    let allowed = |rate| soundcraft_time::SampleRate::new(rate).is_ok() && format.sample_rates().is_none_or(|rates| rates.contains(&rate));
    let session_label = crate::localized_format!("Session rate ({} Hz)", source);
    let selected = chosen.map_or_else(|| session_label.clone(), |rate| format!("{rate} Hz"));
    egui::ComboBox::from_label(crate::localization::text("Sample Rate")).selected_text(selected).show_ui(ui, |ui| {
        if allowed(source) {
            ui.selectable_value(chosen, None, session_label);
        }
        for &rate in format.sample_rates().unwrap_or(PCM_RATES) {
            if soundcraft_time::SampleRate::new(rate).is_ok() {
                ui.selectable_value(chosen, Some(rate), format!("{rate} Hz"));
            }
        }
    });
    let valid = allowed(chosen.unwrap_or(source));
    if !valid {
        ui.label(crate::localization::text("Choose a sample rate supported by this format."));
    }
    valid
}

fn bounce_source_form(ui: &mut egui::Ui, session: &Session, source: &mut Option<BusId>, label: &str) -> bool {
    let main = crate::localization::text("Main Mix");
    let selected = match *source {
        None => main,
        Some(bus) => session.bus(bus).map_or_else(|| crate::localization::text("Unavailable bus"), |bus| bus.name.as_str()),
    };
    egui::ComboBox::from_label(label).selected_text(selected).show_ui(ui, |ui| {
        ui.selectable_value(source, None, main);
        for bus in &session.busses {
            ui.selectable_value(source, Some(bus.id), &bus.name);
        }
    });
    source.is_none_or(|bus| session.bus(bus).is_some())
}

fn movie_audio_sources(ui: &mut egui::Ui, session: &Session, sources: &mut Vec<Option<BusId>>) {
    enum Change {
        Move(usize, usize),
        Remove(usize),
    }
    let mut change = None;
    let count = sources.len();
    egui::ScrollArea::vertical().id_salt("movie_audio_mixes").max_height(220.0).show(ui, |ui| {
        for (index, source) in sources.iter_mut().enumerate() {
            ui.push_id(index, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let number = index + 1;
                    let name = crate::localized_format!("Audio mix {number}", number = number);
                    bounce_source_form(ui, session, source, &name);
                    if count > 1 {
                        let earlier = crate::localized_format!("Move mix {number} earlier", number = number);
                        if ui.add_enabled(index > 0, egui::Button::new(earlier)).clicked() {
                            change = Some(Change::Move(index, index - 1));
                        }
                        let later = crate::localized_format!("Move mix {number} later", number = number);
                        if ui.add_enabled(index + 1 < count, egui::Button::new(later)).clicked() {
                            change = Some(Change::Move(index, index + 1));
                        }
                        let remove = crate::localized_format!("Remove mix {number}", number = number);
                        if ui.button(remove).clicked() {
                            change = Some(Change::Remove(index));
                        }
                    }
                });
            });
        }
    });
    match change {
        Some(Change::Move(from, to)) => sources.swap(from, to),
        Some(Change::Remove(index)) => {
            sources.remove(index);
        }
        None => {}
    }
    if ui.add_enabled(count < soundcraft_engine::io::MAX_MOVIE_AUDIO_STREAMS, egui::Button::new(crate::localization::text("Add audio mix"))).clicked()
    {
        sources.push(session.busses.iter().find(|bus| !sources.contains(&Some(bus.id))).map(|bus| bus.id));
    }
}

fn bounce_dialog_path(engine: &Engine, extension: &str) -> String {
    let parent = engine.path.as_deref().and_then(|path| std::path::Path::new(path).parent()).filter(|parent| !parent.as_os_str().is_empty());
    // A bare session filename falls back to the ordinary save directory unless the user
    // has explicitly configured a project-relative destination.
    if (parent.is_some() || soundcraft_engine::cmd::bounce_folder(engine.session()).is_some())
        && let Some(path) = soundcraft_engine::cmd::project_bounce_path(engine, extension)
    {
        return path.to_string_lossy().into_owned();
    }
    let dir = parent.map_or_else(default_dir, |path| path.display().to_string());
    format!("{dir}/{} Bounce.{extension}", engine.session().name)
}

fn bounce_default_folder_form(app: &mut SoundApp, ui: &mut egui::Ui, path: &mut String, folder: &mut String, format: EncodeFormat) {
    ui.collapsing(crate::localization::text("Default Project Folder"), |ui| {
        let label = crate::localization::text("Folder relative to the session");
        ui.label(label);
        crate::widgets::named_text_field(ui.add(egui::TextEdit::singleline(folder).desired_width(260.0)), label);
        if ui.button(crate::localization::text("Set Default Folder")).clicked()
            && let Ok(result) = app.run("session.bounce_folder", json!({"folder": folder}))
        {
            *folder = result["folder"].as_str().unwrap_or_default().to_owned();
            *path = bounce_dialog_path(&app.engine, format.extension());
        }
    });
}

fn recording_format_choice(ui: &mut egui::Ui, recording_format: &mut RecordingFormat, saved_template: bool) {
    ui.add_enabled_ui(!saved_template, |ui| {
        let selected = if saved_template { "From template" } else { recording_format.label() };
        egui::ComboBox::from_label(crate::localization::text("Recording format")).selected_text(crate::localization::text(selected)).show_ui(
            ui,
            |ui| {
                for format in [RecordingFormat::Wav, RecordingFormat::Aiff] {
                    ui.selectable_value(recording_format, format, crate::localization::text(format.label()));
                }
            },
        );
    });
}

fn new_session_io_profile(app: &mut SoundApp, ui: &mut egui::Ui, path: &mut String) {
    let label = crate::localization::text("I/O Profile");
    ui.label(label);
    ui.horizontal(|ui| {
        crate::widgets::named_text_field(
            ui.add(egui::TextEdit::singleline(path).desired_width(280.0).hint_text(crate::localization::text("Session defaults"))),
            label,
        );
        if let Some(pick) = &app.services.pick_open
            && ui.button(crate::localization::text("Choose I/O Profile…")).clicked()
            && let Some(file) = pick("setup.io_profile_import", &["json"])
        {
            match unicode(&file) {
                Ok(file) => *path = file.into(),
                Err(error) => app.ui.status = crate::localization::error_text(&error.to_string()),
            }
        }
    });
}

fn new_session_location(app: &mut SoundApp, ui: &mut egui::Ui, location: &mut String) {
    let label = crate::localization::text("Project folder location");
    ui.label(label);
    ui.horizontal(|ui| {
        crate::widgets::named_text_field(ui.add(egui::TextEdit::singleline(location).desired_width(280.0)), label);
        if let Some(pick) = &app.services.pick_folder
            && ui.button(crate::localization::text("Browse…")).clicked()
            && let Some(path) = pick(std::path::Path::new(location.as_str()))
        {
            match unicode(&path) {
                Ok(path) => *location = path.into(),
                Err(error) => app.ui.status = crate::localization::error_text(&error.to_string()),
            }
        }
    });
    if !app.ui.session_locations.is_empty() {
        egui::ComboBox::from_label(crate::localization::text("Saved locations"))
            .selected_text(crate::localization::text("Choose location…"))
            .show_ui(ui, |ui| {
                for path in &app.ui.session_locations {
                    ui.selectable_value(location, path.clone(), path);
                }
            });
    }
    ui.label(crate::localization::text("Leave the location blank to create an unsaved session."));
}

fn alternate_playlist_form(
    ui: &mut egui::Ui,
    track: TrackId,
    index: usize,
    original: &str,
    rename: Option<&mut String>,
    enter: bool,
) -> Option<(String, Value)> {
    if let Some(name) = rename {
        name_field(ui, name);
        buttons(ui, "OK", enter)
            .then(|| ("track.playlist_rename".into(), json!({"track": track, "index": index, "expected_name": original, "name": name})))
    } else {
        ui.label(crate::localized_format!("Remove the alternate playlist {name} from this track?", name = original));
        buttons(ui, "Delete", enter).then(|| ("track.playlist_delete".into(), json!({"track": track, "index": index, "expected_name": original})))
    }
}

/// Cancel/OK row; returns true when OK was pressed (or Enter).
fn buttons(ui: &mut egui::Ui, ok: &str, enter: bool) -> bool {
    buttons_enabled(ui, ok, enter, true)
}

/// `buttons`, but a greyed-out OK when the dialog's values can't be submitted yet. Cancel always works.
pub(crate) fn buttons_enabled(ui: &mut egui::Ui, ok: &str, enter: bool, ready: bool) -> bool {
    let mut pressed = enter && ready;
    let mut canceled = false;
    ui.separator();
    ui.horizontal(|ui| {
        if ui.button(crate::localization::text("Cancel")).clicked() {
            canceled = true;
            ui.ctx().memory_mut(|m| m.data.insert_temp(egui::Id::unique("dlg_cancel"), true));
        }
        let b = egui::Button::new(egui::RichText::new(crate::localization::text(ok)).strong()).fill(Tokens::current().accent);
        if ui.add_enabled(ready, b).clicked() {
            pressed = true;
        }
    });
    pressed && !canceled
}

/// A name field that takes the focus with its text selected, so typing replaces the old name.
fn name_field(ui: &mut egui::Ui, name: &mut String) {
    let mut out = egui::TextEdit::singleline(name).show(ui);
    let _ = crate::widgets::named_text_field(out.response.response.clone(), crate::localization::text("Name"));
    if !out.response.has_focus() {
        out.response.request_focus();
        let all = egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(name.chars().count()));
        out.state.cursor.set_char_range(Some(all));
        out.state.store(ui.ctx(), out.response.id);
    }
}

/// The command the Unloop dialog runs: Remove (`remove`) or Flatten.
fn unloop_action(clips: &[ClipId], remove: bool) -> (String, Value) {
    ("clip.unloop".into(), json!({"clips": clips, "mode": if remove { "remove" } else { "flatten" }}))
}

/// The command the tempo-change dialog runs on OK.
fn tempo_change_action(at: Samples, bpm: f64, unit: BeatUnit) -> (String, Value) {
    ("event.tempo".into(), json!({"bpm": bpm, "beat_unit": unit.id(), "at": at}))
}

pub(crate) fn beat_unit_label(unit: BeatUnit) -> String {
    let note = crate::localization::text(unit.note().label());
    match unit.rhythm() {
        BeatRhythm::Straight => note.into(),
        BeatRhythm::Dotted => crate::localized_format!("Dotted {note}", note = note),
        BeatRhythm::Triplet => crate::localized_format!("{note} triplet", note = note),
    }
}

#[derive(Clone, Debug)]
pub struct LoopFadeDialog {
    enabled: bool,
    ms: f64,
    shape: soundcraft_model::FadeShape,
}

impl Default for LoopFadeDialog {
    fn default() -> Self {
        Self { enabled: false, ms: 5.0, shape: soundcraft_model::FadeShape::EqualPower }
    }
}

impl LoopFadeDialog {
    fn show(&mut self, ui: &mut egui::Ui) {
        ui.checkbox(&mut self.enabled, crate::localization::text("Enable Crossfade"));
        if self.enabled {
            ui.horizontal(|ui| {
                let duration = ui.label(crate::localization::text("Crossfade length (ms)"));
                ui.add(egui::DragValue::new(&mut self.ms).range(0.1..=1000.0).speed(0.1)).labelled_by(duration.id);
            });
            let label = crate::localization::text("Crossfade shape");
            egui::ComboBox::from_id_salt("loop_crossfade_shape")
                .selected_text(crate::localization::text(self.shape.label()))
                .show_ui(ui, |ui| {
                    for shape in soundcraft_model::FadeShape::ALL {
                        ui.selectable_value(&mut self.shape, shape, crate::localization::text(shape.label()));
                    }
                })
                .response
                .accessible_name(label);
        }
    }
}

/// The `clip.loop` params the Clip Looping dialog's OK sends; None while the typed length does not
/// read as a duration longer than zero. An untouched length field sends the exact length it was
/// filled with, which its text can round.
fn loop_params(
    s: &Session,
    by: LoopBy,
    count: u32,
    length: &str,
    format: soundcraft_time::TimeFormat,
    start: Samples,
    filled: &(String, Samples),
) -> Option<Value> {
    match by {
        LoopBy::Count => Some(json!({"count": count})),
        LoopBy::Length if length == filled.0 => Some(json!({"length": filled.1})),
        LoopBy::Length => loop_length(s, length, format, start).filter(|l| *l > 0).map(|l| json!({"length": l})),
        LoopBy::Fill => Some(json!({"fill": true})),
    }
}

/// A duration typed in `format`, the way `format_length` writes it, for a span that starts at `start`.
fn loop_length(s: &Session, text: &str, format: soundcraft_time::TimeFormat, start: Samples) -> Option<Samples> {
    soundcraft_model::parse_timeline_duration(s, text, format, start)
}

#[cfg(test)]
mod tests {
    #[test]
    fn score_print_measurements_display_equivalent_inches() {
        use egui_kittest::{
            Harness,
            kittest::{NodeT, Queryable},
        };
        use soundcraft_engine::score::{ScoreLengthUnit, ScoreMargins, ScorePaper};

        let paper = ScorePaper {
            staff_height_mm: 6.35,
            staff_gap_mm: 7.62,
            system_gap_mm: 10.16,
            margins_mm: ScoreMargins { top: 12.7, bottom: 25.4, left: 19.05, right: 31.75 },
            ..Default::default()
        };
        let mut h = Harness::builder().build_ui_state(super::score_staff_and_margin_controls, paper);
        h.run_steps(2);
        let number = |h: &Harness<'_, ScorePaper>, label| h.query_all_by_label(label).find_map(|node| node.accesskit_node().numeric_value()).unwrap();
        assert_eq!(number(&h, "Staff height (0 fits page)"), 6.35);
        h.query_all_by_label("Print measurement units").find(|node| node.accesskit_node().role() == egui::Role::ComboBox).unwrap().click();
        h.run_steps(2);
        h.get_by_label("Inches").click();
        h.run_steps(2);
        for (label, inches) in [
            ("Staff height (0 fits page)", 0.25),
            ("Staff spacing (0 uses default)", 0.3),
            ("System spacing (0 uses default)", 0.4),
            ("Top print margin", 0.5),
            ("Bottom print margin", 1.0),
            ("Left print margin", 0.75),
            ("Right print margin", 1.25),
        ] {
            assert!((number(&h, label) - inches).abs() < 1e-9);
        }
        assert_eq!(*h.state(), ScorePaper { display_unit: ScoreLengthUnit::Inches, ..paper });
    }

    use super::*;

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn open_dialog_claims_synchronized_writer_marker_and_explains_second_client_save_as() {
        use egui_kittest::{Harness, kittest::Queryable};
        let root = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "soundcraft-writer-ui").unwrap();
        let path = root.join("Shared.scraft");
        soundcraft_engine::io::save_session(&mut Engine::default(), path.to_str().unwrap()).unwrap();
        let make_app = || {
            let path = path.clone();
            let services = crate::Services { pick_open: Some(Box::new(move |_, _| Some(path.clone()))), ..Default::default() };
            let mut app = SoundApp::new(Engine::default(), None, services);
            crate::menus::invoke_menu(&mut app, "session.open", "File > Open Session...");
            app
        };
        let make_harness = || {
            Harness::builder()
                .with_context_setup(|ctx| {
                    crate::framework::install_headless(ctx);
                    crate::fonts::install(ctx, true);
                })
                .with_size(vec2(1000.0, 700.0))
                .build_ui_state(|ui, app| show(app, ui.ctx()), make_app())
        };
        let open = |h: &mut Harness<'_, SoundApp>| {
            h.get_by_label("Browse…").click_accesskit();
            h.run_steps(2);
            h.get_by_role_and_label(egui::Role::Button, "OK").click_accesskit();
            h.run_steps(3);
        };

        let mut owner = make_harness();
        owner.run_steps(3);
        owner.get_by_role_and_label(egui::Role::CheckBox, "Protect synchronized session from another writer").focus();
        owner.run_steps(1);
        owner.key_press(egui::Key::Space);
        owner.run_steps(2);
        open(&mut owner);
        assert_eq!(owner.state().engine.path.as_deref(), path.to_str());
        assert_eq!(owner.state().ui.status, "This session is protected from another writer while it is open.");
        let mut second = make_harness();
        second.run_steps(3);
        open(&mut second);
        assert!(second.state().engine.path.is_none());
        assert_eq!(second.state().ui.status, "Another client is editing this session. Use Save As to keep your changes in a separate file.");
        owner.state_mut().run("session.close", json!({})).unwrap();
        assert!(!root.join("Shared.scraft.soundcraft-writer").exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn bounce_movie_dialog_renders_the_selected_picture_with_timecode() {
        use egui_kittest::{Harness, kittest::Queryable};

        struct Scratch(std::path::PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let dir = Scratch(soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "sc-bounce-movie-dialog").unwrap());
        let input = dir.0.join("Source.mp4");
        let output = dir.0.join("Selected.mov");
        std::fs::write(&input, soundcraft_video::synth::h264_mp4(8, 2).unwrap()).unwrap();
        let picked = output.clone();
        let mut engine = Engine::default();
        engine.session_mut().frame_rate = soundcraft_time::FrameRate::Fps24;
        engine.execute("file.import_video", &json!({"path":input,"import_audio":false})).unwrap();
        engine.execute("edit.select", &json!({"start":4_000,"end":10_000})).unwrap();
        let services = crate::Services { pick_save: Some(Box::new(move |_, _| Some(picked.clone()))), ..Default::default() };
        let mut app = SoundApp::new(engine, None, services);
        crate::menus::invoke_menu(&mut app, "file.bounce_movie", "File > Bounce Movie...");
        let mut h = Harness::builder()
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, true);
            })
            .with_size(vec2(1000.0, 700.0))
            .build_ui_state(
                |ui, app| {
                    crate::bounce::step(app, ui.ctx());
                    show(app, ui.ctx());
                },
                app,
            );
        h.run_steps(3);
        h.get_by_role_and_label(egui::Role::CheckBox, "Include timecode track");
        h.get_by_label("Browse…").click();
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::Button, "Bounce").focus();
        h.run_steps(1);
        h.key_press(egui::Key::Enter);
        h.run_steps(12);
        assert!(output.is_file(), "{}", h.state().ui.status);
        let bytes = std::fs::read(&output).unwrap();
        let movie = soundcraft_video::isobmff::open(&bytes).unwrap();
        assert!(movie.tracks.iter().any(|track| matches!(
            track.codec(),
            Some(soundcraft_video::isobmff::CodecConfig::Timecode(tc)) if tc.start_frame == Some(2)
        )));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn bounce_movie_dialog_audio_codec_choice_delivers_aac() {
        use egui_kittest::{Harness, kittest::Queryable};

        struct Scratch(std::path::PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let dir = Scratch(soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "sc-movie-aac-dialog").unwrap());
        let input = dir.0.join("Source.mov");
        let output = dir.0.join("AAC.mov");
        std::fs::write(&input, soundcraft_video::synth::mjpeg_pcm_mov(4).unwrap()).unwrap();
        let picked = output.clone();
        let mut engine = Engine::default();
        engine.execute("file.import_video", &json!({"path":input})).unwrap();
        let services = crate::Services { pick_save: Some(Box::new(move |_, _| Some(picked.clone()))), ..Default::default() };
        let mut app = SoundApp::new(engine, None, services);
        crate::menus::invoke_menu(&mut app, "file.bounce_movie", "File > Bounce Movie...");
        let mut h = Harness::builder()
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, true);
            })
            .with_size(vec2(1000.0, 700.0))
            .build_ui_state(
                |ui, app| {
                    crate::bounce::step(app, ui.ctx());
                    show(app, ui.ctx());
                },
                app,
            );
        h.run_steps(3);
        h.get_by_role_and_label(egui::Role::ComboBox, "Movie audio codec").focus();
        h.run_steps(1);
        h.key_press(egui::Key::Enter);
        h.run_steps(2);
        h.get_by_label("AAC").click();
        h.run_steps(2);
        h.get_by_label("Browse…").click();
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::Button, "Bounce").click();
        for _ in 0..100 {
            h.step();
            if output.is_file() {
                break;
            }
        }
        assert!(output.is_file(), "{}", h.state().ui.status);
        let bytes = std::fs::read(output).unwrap();
        let movie = soundcraft_video::isobmff::open(&bytes).unwrap();
        assert!(movie.tracks.iter().any(|track| matches!(track.codec(), Some(soundcraft_video::isobmff::CodecConfig::Aac(_)))));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn bounce_movie_dialog_can_exclude_existing_picture_and_keep_the_sample_range() {
        use egui_kittest::{Harness, kittest::Queryable};

        struct Scratch(std::path::PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let dir = Scratch(soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "sc-audio-only-mov-dialog").unwrap());
        let input = dir.0.join("Source.mov");
        let output = dir.0.join("Audio Only.mov");
        std::fs::write(&input, soundcraft_video::synth::mjpeg_pcm_mov(8).unwrap()).unwrap();
        let picked = output.clone();
        let mut engine = Engine::default();
        engine.execute("file.import_video", &json!({"path":input})).unwrap();
        engine.execute("edit.select", &json!({"start":4_037,"end":10_041})).unwrap();
        let services = crate::Services { pick_save: Some(Box::new(move |_, _| Some(picked.clone()))), ..Default::default() };
        let mut app = SoundApp::new(engine, None, services);
        crate::menus::invoke_menu(&mut app, "file.bounce_movie", "File > Bounce Movie...");
        let mut h = Harness::builder()
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, true);
            })
            .with_size(vec2(1000.0, 700.0))
            .build_ui_state(
                |ui, app| {
                    crate::bounce::step(app, ui.ctx());
                    show(app, ui.ctx());
                },
                app,
            );
        h.run_steps(3);
        h.get_by_role_and_label(egui::Role::CheckBox, "Include picture").focus();
        h.run_steps(1);
        h.key_press(egui::Key::Space);
        h.run_steps(2);
        h.get_by_label("Browse…").click();
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::Button, "Bounce").click();
        h.run_steps(15);
        assert!(output.is_file(), "{}", h.state().ui.status);
        let bytes = std::fs::read(output).unwrap();
        let movie = soundcraft_video::isobmff::open(&bytes).unwrap();
        assert_eq!(movie.tracks.len(), 1);
        assert_eq!(movie.tracks[0].kind, soundcraft_video::isobmff::TrackKind::Audio);
        let (_, audio) = craft_audio::decode(&bytes, Some("mov")).unwrap();
        assert_eq!(audio.frames(), 6_004);
        assert!(audio.peak() > 0.05);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn bounce_movie_dialog_keeps_the_user_order_of_audio_mixes() {
        use egui_kittest::{Harness, kittest::Queryable};
        use soundcraft_model::{ChannelFormat, Route, SendSlot, TrackKind};

        struct Scratch(std::path::PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let dir = Scratch(soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "sc-movie-streams-dialog").unwrap());
        let input = dir.0.join("Source.mov");
        let output = dir.0.join("Delivery.mov");
        std::fs::write(&input, soundcraft_video::synth::mjpeg_pcm_mov(8).unwrap()).unwrap();
        let picked = output.clone();
        let mut engine = Engine::default();
        engine.session_mut().frame_rate = soundcraft_time::FrameRate::Fps24;
        engine.execute("file.import_video", &json!({"path":input})).unwrap();
        engine.execute("edit.select", &json!({"start":4_000,"end":16_000})).unwrap();
        let s = engine.session_mut();
        let program = s.add_bus("Program", ChannelFormat::Stereo);
        let dialogue = s.add_bus("Dialogue", ChannelFormat::Mono);
        let track = s.tracks.iter_mut().find(|track| track.kind == TrackKind::Audio).unwrap();
        track.mixer.output = Route::Bus(program);
        track.mixer.sends[0] = Some(SendSlot::new(Route::Bus(dialogue)));
        let services = crate::Services { pick_save: Some(Box::new(move |_, _| Some(picked.clone()))), ..Default::default() };
        let mut app = SoundApp::new(engine, None, services);
        crate::menus::invoke_menu(&mut app, "file.bounce_movie", "File > Bounce Movie...");
        let mut h = Harness::builder()
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, true);
            })
            .with_size(vec2(1100.0, 750.0))
            .build_ui_state(
                |ui, app| {
                    crate::bounce::step(app, ui.ctx());
                    show(app, ui.ctx());
                },
                app,
            );
        h.run_steps(3);
        h.get_by_role_and_label(egui::Role::ComboBox, "Audio mix 1").focus();
        h.run_steps(1);
        h.key_press(egui::Key::Enter);
        h.run_steps(2);
        h.get_by_label("Program").click();
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::Button, "Add audio mix").click();
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::Button, "Move mix 2 earlier").focus();
        h.run_steps(1);
        h.key_press(egui::Key::Space);
        h.run_steps(2);
        h.get_by_label("Browse…").click();
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::Button, "Bounce").click();
        h.run_steps(35);
        assert!(output.is_file(), "{}", h.state().ui.status);
        let bytes = std::fs::read(output).unwrap();
        let movie = soundcraft_video::isobmff::open(&bytes).unwrap();
        use soundcraft_video::isobmff::TrackKind as StreamKind;
        let audio = movie.tracks.iter().filter(|track| track.kind == StreamKind::Audio).map(|track| track.handler_name.as_str()).collect::<Vec<_>>();
        assert_eq!(audio, ["Dialogue", "Program"]);
        assert!(movie.tracks.iter().any(|track| track.kind == StreamKind::Video));
        assert!(
            movie
                .tracks
                .iter()
                .any(|track| matches!(track.codec(), Some(soundcraft_video::isobmff::CodecConfig::Timecode(tc)) if tc.start_frame == Some(2)))
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn bounce_movie_dialog_offers_source_packets_and_visible_timecode_as_distinct_choices() {
        use egui_kittest::{Harness, kittest::Queryable};
        use soundcraft_video::isobmff::{CodecConfig, TrackKind};

        struct Scratch(std::path::PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let dir = Scratch(soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "sc-movie-picture-dialog").unwrap());
        let input = dir.0.join("Source.mp4");
        let picture = soundcraft_video::synth::h264_mp4_with(8, 2, 8, 6, 24, &|_, _, _| [90, 128, 128]).unwrap();
        std::fs::write(&input, picture).unwrap();
        for (choice, rendered) in [("Use source picture packets", false), ("Burn timecode into picture", true)] {
            let output = dir.0.join(format!("{rendered}.mov"));
            let picked = output.clone();
            let mut engine = Engine::default();
            engine.session_mut().frame_rate = soundcraft_time::FrameRate::Fps24;
            engine.execute("file.import_video", &json!({"path":input,"import_audio":false})).unwrap();
            let services = crate::Services { pick_save: Some(Box::new(move |_, _| Some(picked.clone()))), ..Default::default() };
            let mut app = SoundApp::new(engine, None, services);
            crate::menus::invoke_menu(&mut app, "file.bounce_movie", "File > Bounce Movie...");
            let mut h = Harness::builder()
                .with_context_setup(|ctx| {
                    crate::framework::install_headless(ctx);
                    crate::fonts::install(ctx, true);
                })
                .with_size(vec2(1000.0, 700.0))
                .build_ui_state(
                    |ui, app| {
                        crate::bounce::step(app, ui.ctx());
                        show(app, ui.ctx());
                    },
                    app,
                );
            h.run_steps(3);
            h.get_by_role_and_label(egui::Role::CheckBox, choice).focus();
            h.run_steps(1);
            h.key_press(egui::Key::Space);
            h.run_steps(2);
            h.get_by_label("Browse…").click();
            h.run_steps(2);
            h.get_by_role_and_label(egui::Role::Button, "Bounce").click();
            h.run_steps(40);
            assert!(output.is_file(), "{}", h.state().ui.status);
            let bytes = std::fs::read(output).unwrap();
            let movie = soundcraft_video::isobmff::open(&bytes).unwrap();
            let stream = movie.tracks.iter().find(|track| track.kind == TrackKind::Video).unwrap();
            let codec = stream.codec().unwrap();
            if rendered {
                assert!(matches!(codec, CodecConfig::Jpeg { .. }));
                let frame = soundcraft_video::Movie::open(bytes).unwrap().frame_at(0.0).unwrap();
                assert!(frame.rgba.chunks_exact(4).any(|p| p[0] >= 192 && p[1] >= 192 && p[2] >= 192));
            } else {
                assert!(matches!(codec, CodecConfig::Avc(_)));
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn audio_cd_dialog_extracts_only_the_selected_pcm_sectors_from_a_cue_image() {
        use egui_kittest::{Harness, kittest::Queryable};

        let root = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "sc-cue-track").unwrap();
        let image = root.join("Original Disc.wav");
        let cue = root.join("Original Disc.cue");
        let block = |before, inside, after| [vec![before; 1_176], vec![inside; 588], vec![after; 588]].concat();
        let audio = craft_audio::AudioBuffer { sample_rate: 44_100, channels: vec![block(-0.125, 0.25, 0.75), block(0.125, -0.5, -0.75)] };
        let options = craft_audio::EncodeOptions::new(craft_audio::EncodeFormat::Wav).with_bit_depth(craft_audio::BitDepth::Int16);
        std::fs::write(&image, craft_audio::encode(&audio, &options).unwrap()).unwrap();
        std::fs::write(&cue, "FILE \"Original Disc.wav\" WAVE\n  TRACK 01 AUDIO\n    INDEX 01 00:00:00\n  TRACK 02 AUDIO\n    INDEX 01 00:00:02\n  TRACK 03 AUDIO\n    INDEX 01 00:00:03\n").unwrap();

        let mut engine = Engine::default();
        engine.session_mut().sample_rate = soundcraft_time::SampleRate::new(44_100).unwrap();
        engine.execute("edit.select", &json!({"start": 1000})).unwrap();
        let picked = cue.clone();
        let services = crate::Services {
            pick_open: Some(Box::new(move |_, ext| {
                assert_eq!(ext, ["cue"]);
                Some(picked.clone())
            })),
            ..Default::default()
        };
        let mut app = SoundApp::new(engine, None, services);
        crate::menus::invoke_menu(&mut app, "file.import_cd_track", "File > Import > Audio CD Track...");
        let mut h = Harness::builder()
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, true);
            })
            .with_size(vec2(1000.0, 700.0))
            .build_ui_state(|ui, app| show(app, ui.ctx()), app);
        h.run_steps(3);
        h.get_by_label("Browse…").click();
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::ComboBox, "CD track number").click();
        h.run_steps(2);
        h.get_by_label("02").click();
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::Button, "OK").click();
        h.run_steps(3);

        let session = h.state().engine.session();
        assert_eq!(session.tracks.len(), 1, "{:?}", h.state().ui.status);
        let clip = &session.tracks[0].clips()[0];
        assert_eq!((clip.name.as_str(), clip.start, clip.length), ("CD Track 02", 1000, 588));
        let recovered = &session.pool.get(clip.source().unwrap()).unwrap().buffer;
        assert_eq!((recovered.sample_rate, recovered.num_channels(), recovered.frames()), (44_100, 2, 588));
        assert!(recovered.channels[0].iter().all(|sample| (sample - 0.25).abs() <= 1.0 / 32_768.0));
        assert!(recovered.channels[1].iter().all(|sample| (sample + 0.5).abs() <= 1.0 / 32_768.0));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn clip_group_dialog_can_reopen_two_ranges_that_share_an_existing_media_file() {
        use egui_kittest::{Harness, kittest::Queryable};
        use soundcraft_model::{Clip, SourceId, TrackId};

        let root = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "sc-clip-references").unwrap();
        let media = root.join("Media");
        std::fs::create_dir(&media).unwrap();
        let wave = media.join("Common.wav");
        let group = root.join("Two Ranges.scgrp");
        let samples: Vec<f32> = (0..4096).map(|frame| ((frame % 31) as f32 - 15.0) / 32.0).collect();
        let audio = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![samples.clone()] };
        let opts = craft_audio::EncodeOptions::new(craft_audio::EncodeFormat::Wav).with_bit_depth(craft_audio::BitDepth::Float32);
        let bytes = craft_audio::encode(&audio, &opts).unwrap();
        std::fs::write(&wave, &bytes).unwrap();

        let mut engine = Engine::default();
        let import = engine.execute("file.import_audio", &json!({"path": wave})).unwrap();
        let track = TrackId(import["imported"][0]["track"].as_u64().unwrap());
        let source = SourceId(import["imported"][0]["source"].as_u64().unwrap());
        let session = engine.session_mut();
        let first = Clip::audio(session.new_clip_id(), "First", source, 320, 120, 480);
        let second = Clip::audio(session.new_clip_id(), "Second", source, 1900, 1200, 640);
        session.edit.selected_clips = vec![first.id, second.id];
        session.track_mut(track).unwrap().playlist_mut().unwrap().clips = vec![first, second];

        let open = group.clone();
        let save = group.clone();
        let services = crate::Services {
            pick_save: Some(Box::new(move |_, _| Some(save.clone()))),
            pick_open: Some(Box::new(move |_, _| Some(open.clone()))),
            ..Default::default()
        };
        let mut app = SoundApp::new(engine, None, services);
        crate::menus::invoke_menu(&mut app, "file.export_clip_groups", "Clip List > Export Clip Groups...");
        let mut h = Harness::builder()
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, true);
            })
            .with_size(vec2(1000.0, 700.0))
            .build_ui_state(|ui, app| show(app, ui.ctx()), app);
        h.run_steps(3);
        h.get_by_label("Browse…").click();
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::CheckBox, "Reference existing media").focus();
        h.run_steps(2);
        h.key_press(egui::Key::Space);
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::Button, "OK").click();
        h.run_steps(3);

        let manifest: Value = serde_json::from_slice(&std::fs::read(group).unwrap()).unwrap();
        assert_eq!(manifest["version"], 2);
        assert_eq!(manifest["audio"].as_object().unwrap().values().collect::<Vec<_>>(), [&json!("Media/Common.wav")]);
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 2);

        h.state_mut().engine = Engine::default();
        crate::menus::invoke_menu(h.state_mut(), "file.import_clip_groups", "File > Import > Clip Groups...");
        h.run_steps(3);
        h.get_by_label("Browse…").click();
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::Button, "OK").click();
        h.run_steps(3);
        let session = h.state().engine.session();
        assert_eq!(session.tracks.len(), 1, "{:?}", h.state().ui.status);
        assert_eq!(session.sources.len(), 1);
        let clips = session.tracks[0].clips();
        assert_eq!(clips.iter().map(|clip| (clip.start, clip.source_offset(), clip.length)).collect::<Vec<_>>(), [(0, 320, 480), (1080, 1900, 640)]);
        let recovered = &session.pool.get(session.sources[0].id).unwrap().buffer.channels[0];
        assert_eq!(recovered, &samples);
        assert_eq!(std::fs::read(wave).unwrap(), bytes);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn audio_import_resampling_modes_preserve_duration_and_reject_out_of_band_audio() {
        use egui_kittest::{Harness, kittest::Queryable};
        use soundcraft_engine::io::ResampleQuality;

        let file = std::env::temp_dir().join(format!("sc-sample-rate-modes-{}.wav", std::process::id()));
        let wave = |frequency: f64, index: usize, rate: f64| (std::f64::consts::TAU * frequency * index as f64 / rate).sin();
        let samples = (0..9_600).map(|index| (0.5 * wave(6_000.0, index, 96_000.0) + 0.4 * wave(34_000.0, index, 96_000.0)) as f32).collect();
        let audio = craft_audio::AudioBuffer { sample_rate: 96_000, channels: vec![samples] };
        let options = craft_audio::EncodeOptions::new(craft_audio::EncodeFormat::Wav).with_bit_depth(craft_audio::BitDepth::Float32);
        std::fs::write(&file, craft_audio::encode(&audio, &options).unwrap()).unwrap();

        let mut rendered = Vec::new();
        for (label, quality, max_alias) in [("High quality", ResampleQuality::High, 0.001), ("Fast conversion", ResampleQuality::Fast, 0.006)] {
            let picked = file.clone();
            let services = crate::Services { pick_open: Some(Box::new(move |_, _| Some(picked.clone()))), ..Default::default() };
            let mut app = SoundApp::new(Engine::default(), None, services);
            crate::menus::invoke_menu(&mut app, "file.import_audio", "File > Import > Audio...");
            let mut h = Harness::builder()
                .with_context_setup(|ctx| {
                    crate::framework::install_headless(ctx);
                    crate::fonts::install(ctx, true);
                })
                .with_size(vec2(1000.0, 700.0))
                .build_ui_state(
                    |ui, app| {
                        show(app, ui.ctx());
                        crate::import::step(app, ui.ctx());
                    },
                    app,
                );
            h.run_steps(3);
            h.get_by_label("Browse…").click();
            h.run_steps(2);
            h.get_by_role_and_label(egui::Role::ComboBox, "Sample rate conversion").click();
            h.run_steps(2);
            h.get_by_label(label).click();
            h.run_steps(2);
            h.get_by_role_and_label(egui::Role::Button, "OK").click();
            for _ in 0..200 {
                h.run_steps(1);
                if !h.state().engine.session().tracks.is_empty() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            let session = h.state().engine.session();
            assert_eq!(session.tracks.len(), 1, "{:?}", h.state().ui.status);
            assert_eq!(session.tracks[0].clips()[0].length, 4_800);
            let data = &session.pool.get(session.sources[0].id).unwrap().buffer.channels[0];
            let center = &data[480..4320];
            let amplitude = |frequency| {
                2.0 * center.iter().enumerate().map(|(index, &sample)| f64::from(sample) * wave(frequency, index, 48_000.0)).sum::<f64>()
                    / center.len() as f64
            };
            assert!((amplitude(6_000.0) - 0.5).abs() < 0.005);
            assert!(amplitude(14_000.0).abs() < max_alias);
            rendered.push(data.clone());

            let result = h.state_mut().engine.execute("file.import_audio", &json!({"path": file, "resample_quality": quality.id()})).unwrap();
            assert_eq!(result["resample_quality"], quality.id());
        }
        assert_ne!(rendered[0], rendered[1]);
        std::fs::remove_file(file).unwrap();
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn write_tagged_loop(path: &std::path::Path, bpm: f32, beats: u32, flags: u32) {
        let frames = (48_000.0 * 60.0 * beats as f64 / f64::from(bpm)).round() as usize;
        let samples: Vec<f32> = (0..frames).map(|frame| (frame as f32 * std::f32::consts::TAU * 440.0 / 48_000.0).sin() * 0.2).collect();
        let audio = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![samples] };
        let options = craft_audio::EncodeOptions::new(craft_audio::EncodeFormat::Wav);
        let mut bytes = craft_audio::encode(&audio, &options).unwrap();
        let mut chunk = [0u8; 24];
        chunk[..4].copy_from_slice(&flags.to_le_bytes());
        chunk[12..16].copy_from_slice(&beats.to_le_bytes());
        chunk[16..18].copy_from_slice(&4u16.to_le_bytes());
        chunk[18..20].copy_from_slice(&4u16.to_le_bytes());
        chunk[20..24].copy_from_slice(&bpm.to_le_bytes());
        bytes.extend_from_slice(b"acid");
        bytes.extend_from_slice(&24u32.to_le_bytes());
        bytes.extend_from_slice(&chunk);
        let size = u32::try_from(bytes.len() - 8).unwrap();
        bytes[4..8].copy_from_slice(&size.to_le_bytes());
        std::fs::write(path, bytes).unwrap();
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn wait_for_imported_audio(harness: &mut egui_kittest::Harness<'_, SoundApp>) {
        for _ in 0..400 {
            harness.run_steps(1);
            if !harness.state().engine.session().tracks.is_empty() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("audio import did not finish: {:?}", harness.state().ui.status);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn audio_import_adopts_declared_loop_tempo_only_when_chosen_for_an_empty_session() {
        use egui_kittest::{Harness, kittest::Queryable};

        let file = std::env::temp_dir().join(format!("sc-loop-tempo-{}.wav", std::process::id()));
        write_tagged_loop(&file, 96.0, 4, 0);
        for adopt in [false, true] {
            let picked = file.clone();
            let services = crate::Services { pick_open: Some(Box::new(move |_, _| Some(picked.clone()))), ..Default::default() };
            let mut app = SoundApp::new(Engine::default(), None, services);
            crate::menus::invoke_menu(&mut app, "file.import_audio", "File > Import > Audio...");
            let mut h = Harness::builder()
                .with_context_setup(|ctx| {
                    crate::framework::install_headless(ctx);
                    crate::fonts::install(ctx, true);
                })
                .with_size(vec2(1000.0, 700.0))
                .build_ui_state(
                    |ui, app| {
                        show(app, ui.ctx());
                        crate::import::step(app, ui.ctx());
                    },
                    app,
                );
            h.run_steps(3);
            h.get_by_label("Browse…").click();
            h.run_steps(2);
            if adopt {
                h.get_by_role_and_label(egui::Role::CheckBox, "Use tagged loop tempo in an empty session").focus();
                h.run_steps(2);
                h.key_press(egui::Key::Space);
                h.run_steps(2);
            }
            h.get_by_role_and_label(egui::Role::Button, "OK").click();
            wait_for_imported_audio(&mut h);
            let session = h.state().engine.session();
            assert_eq!(session.tracks.len(), 1, "{:?}", h.state().ui.status);
            assert_eq!(session.tracks[0].clips()[0].length, 120_000);
            assert_eq!(session.tempo.tempo_at_tick(0), if adopt { 96.0 } else { 120.0 });
        }
        std::fs::remove_file(file).unwrap();
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn audio_import_conforms_a_tagged_two_bar_loop_and_leaves_the_one_shot_unchanged() {
        use egui_kittest::{Harness, kittest::Queryable};

        let dir = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "sc-conform-loop").unwrap();
        let loop_file = dir.join("Two Bars.wav");
        let one_shot = dir.join("One Shot.wav");
        write_tagged_loop(&loop_file, 120.0, 8, 0);
        write_tagged_loop(&one_shot, 120.0, 1, 1);
        let services = crate::Services { pick_open: Some(Box::new(move |_, _| Some(loop_file.clone()))), ..Default::default() };
        let mut engine = Engine::default();
        engine.session_mut().tempo.set_tempo(0, 90.0).unwrap();
        let mut app = SoundApp::new(engine, None, services);
        crate::menus::invoke_menu(&mut app, "file.import_audio", "File > Import > Audio...");
        let mut h = Harness::builder()
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, true);
            })
            .with_size(vec2(1000.0, 700.0))
            .build_ui_state(
                |ui, app| {
                    show(app, ui.ctx());
                    crate::import::step(app, ui.ctx());
                },
                app,
            );
        h.run_steps(3);
        h.get_by_label("Browse…").click();
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::CheckBox, "Conform tagged loops to session tempo").focus();
        h.run_steps(2);
        h.key_press(egui::Key::Space);
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::Button, "OK").click();
        wait_for_imported_audio(&mut h);

        let session = h.state().engine.session();
        assert_eq!(session.tracks.len(), 1, "{:?}", h.state().ui.status);
        let clip = &session.tracks[0].clips()[0];
        assert_eq!(clip.length, 256_000);
        assert!((soundcraft_engine::cmd::elastic_ratio(session, clip.id).unwrap() - 4.0 / 3.0).abs() < 1e-9);
        assert_eq!(session.tempo.tempo_at_tick(0), 90.0);
        let samples = &session.pool.get(clip.source().unwrap()).unwrap().buffer.channels[0];
        let tone = &samples[96_000..120_000];
        let crossings = tone.windows(2).filter(|pair| pair[0] <= 0.0 && pair[1] > 0.0).count();
        assert!((205..=235).contains(&crossings), "two-bar 440 Hz loop, zero crossings in half a second: {crossings}");

        h.state_mut().engine.execute("file.import_audio", &json!({"path": one_shot, "conform_loop_tempo": true})).unwrap();
        let session = h.state().engine.session();
        assert_eq!(session.tracks[1].clips()[0].length, 24_000);
        assert_eq!(soundcraft_engine::cmd::elastic_ratio(session, session.tracks[1].clips()[0].id), Some(1.0));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn midi_import_dialog_splits_format_zero_notes_and_controllers_by_channel() {
        use egui_kittest::{Harness, kittest::Queryable};
        use soundcraft_model::ClipContent;

        let file = std::env::temp_dir().join(format!("sc-midi-import-channels-{}.mid", std::process::id()));
        // Format 0, 96 PPQ. Notes on channels 2 and 10, and a controller-only channel 5.
        let bytes =
            b"MThd\0\0\0\x06\0\0\0\x01\0\x60MTrk\0\0\0\x18\0\x91\x3C\x64\0\x99\x26\x64\x30\xB4\x07\x50\x30\x81\x3C\x40\0\x89\x26\x40\0\xFF\x2F\0";
        std::fs::write(&file, bytes).unwrap();
        let picked = file.clone();
        let services = crate::Services { pick_open: Some(Box::new(move |_, _| Some(picked.clone()))), ..Default::default() };
        let mut app = SoundApp::new(Engine::default(), None, services);
        crate::menus::invoke_menu(&mut app, "file.import_midi", "File > Import > MIDI...");
        let mut h = Harness::builder()
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, true);
            })
            .with_size(vec2(1000.0, 700.0))
            .build_ui_state(|ui, app| show(app, ui.ctx()), app);
        h.run_steps(3);
        h.get_by_label("Browse…").click();
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::CheckBox, "Split format 0 by MIDI channel").focus();
        h.run_steps(2);
        h.key_press(egui::Key::Space);
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::Button, "OK").focus();
        h.run_steps(2);
        h.key_press(egui::Key::Enter);
        h.run_steps(2);
        std::fs::remove_file(file).unwrap();

        assert!(h.state().dialogs.open_name().is_none(), "{:?}", h.state().ui.status);
        let tracks = &h.state().engine.session().tracks;
        assert_eq!(tracks.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["MIDI · Ch 2", "MIDI · Ch 5", "MIDI · Ch 10"]);
        for (track, channel) in tracks.iter().zip([1, 4, 9]) {
            let ClipContent::Midi { sequence } = &track.clips()[0].content else { panic!("expected MIDI clip") };
            if channel == 4 {
                assert!(sequence.notes.is_empty());
                assert_eq!(sequence.ctrls.iter().map(|event| (event.channel, event.tick, event.value)).collect::<Vec<_>>(), [(4, 480, 80)]);
            } else {
                assert!(sequence.ctrls.is_empty());
                assert_eq!(sequence.notes.iter().map(|note| (note.channel, note.start, note.length)).collect::<Vec<_>>(), [(channel, 0, 960)]);
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn midi_import_dialog_creates_a_plain_midi_track_without_loading_an_instrument() {
        use egui_kittest::{Harness, kittest::Queryable};
        use soundcraft_model::{ClipContent, TrackKind};

        let file = std::env::temp_dir().join(format!("sc-midi-import-plain-{}.mid", std::process::id()));
        let bytes = b"MThd\0\0\0\x06\0\0\0\x01\0\x60MTrk\0\0\0\x0C\0\x92\x40\x60\x60\x82\x40\x40\0\xFF\x2F\0";
        std::fs::write(&file, bytes).unwrap();
        let picked = file.clone();
        let services = crate::Services { pick_open: Some(Box::new(move |_, _| Some(picked.clone()))), ..Default::default() };
        let mut app = SoundApp::new(Engine::default(), None, services);
        crate::menus::invoke_menu(&mut app, "file.import_midi", "File > Import > MIDI...");
        let mut h = Harness::builder()
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, true);
            })
            .with_size(vec2(1000.0, 700.0))
            .build_ui_state(|ui, app| show(app, ui.ctx()), app);
        h.run_steps(3);
        h.get_by_label("Browse…").click();
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::ComboBox, "Create tracks as").click();
        h.run_steps(2);
        h.get_by_label("MIDI tracks").click();
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::Button, "OK").click();
        h.run_steps(2);

        assert!(h.state().dialogs.open_name().is_none(), "{:?}", h.state().ui.status);
        let [track] = h.state().engine.session().tracks.as_slice() else { panic!("expected one MIDI track") };
        assert_eq!(track.kind, TrackKind::Midi);
        assert!(track.instrument.is_none() && track.mixer.inserts.iter().all(Option::is_none));
        let ClipContent::Midi { sequence } = &track.clips()[0].content else { panic!("expected MIDI clip") };
        let [note] = sequence.notes.as_slice() else { panic!("expected one MIDI note") };
        assert_eq!((note.channel, note.pitch, note.velocity, note.length), (2, 64, 96, 960));

        let legacy = h.state_mut().engine.execute("file.import_midi", &json!({"path": file}));
        std::fs::remove_file(file).unwrap();
        legacy.unwrap();
        let old_track = &h.state().engine.session().tracks[1];
        assert_eq!(old_track.kind, TrackKind::Instrument);
        assert!(old_track.instrument.is_some());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn midi_import_dialog_maps_key_changes_at_project_tempo_when_tempo_import_is_disabled() {
        use egui_kittest::{Harness, kittest::Queryable};
        use soundcraft_midi::{PPQ, Smf, write_smf};

        let file = std::env::temp_dir().join(format!("sc-midi-import-keys-{}.mid", std::process::id()));
        let smf = Smf {
            tempos: vec![(0, 192.0), (i64::from(PPQ), 170.0)],
            meters: vec![(0, 5, 8)],
            key_sigs: vec![(0, -7, false), (i64::from(PPQ), 3, true)],
            ..Default::default()
        };
        std::fs::write(&file, write_smf(&smf).unwrap()).unwrap();
        let picked = file.clone();
        let services = crate::Services { pick_open: Some(Box::new(move |_, _| Some(picked.clone()))), ..Default::default() };
        let mut engine = Engine::default();
        let session = engine.session_mut();
        session.tempo.set_tempo(0, 96.0).unwrap();
        session.key_signatures = vec![(0, "C major".into()), (15_000, "E major".into())];
        let original_tempo = session.tempo.clone();
        let mut app = SoundApp::new(engine, None, services);
        crate::menus::invoke_menu(&mut app, "file.import_midi", "File > Import > MIDI...");
        let mut h = Harness::builder()
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, true);
            })
            .with_size(vec2(1000.0, 700.0))
            .build_ui_state(|ui, app| show(app, ui.ctx()), app);
        h.run_steps(3);
        h.get_by_label("Browse…").click();
        h.run_steps(2);
        for label in ["Import tempo and meter", "Import key signatures"] {
            h.get_by_role_and_label(egui::Role::CheckBox, label).focus();
            h.run_steps(2);
            h.key_press(egui::Key::Space);
            h.run_steps(2);
        }
        h.get_by_role_and_label(egui::Role::Button, "OK").click();
        h.run_steps(2);
        std::fs::remove_file(file).unwrap();

        assert!(h.state().dialogs.open_name().is_none(), "{:?}", h.state().ui.status);
        let session = h.state().engine.session();
        assert_eq!(session.tempo.tempos(), original_tempo.tempos());
        assert_eq!(session.tempo.meters(), original_tempo.meters());
        assert_eq!(session.key_signatures, [(0, "Cb major".into()), (15_000, "E major".into()), (30_000, "F# minor".into())]);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn bounce_movie_dialog_selects_h264_and_a_target_picture_bitrate() {
        use egui_kittest::{Harness, kittest::Queryable};
        use soundcraft_video::isobmff::CodecConfig;
        struct Scratch(std::path::PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let dir = Scratch(soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "sc-movie-codec-dialog").unwrap());
        let input = dir.0.join("Source.mp4");
        let output = dir.0.join("H264.mov");
        std::fs::write(&input, soundcraft_video::synth::h264_mp4(8, 2).unwrap()).unwrap();
        let picked = output.clone();
        let mut engine = Engine::default();
        engine.session_mut().frame_rate = soundcraft_time::FrameRate::Fps24;
        engine.execute("file.import_video", &json!({"path":input,"import_audio":false})).unwrap();
        let services = crate::Services { pick_save: Some(Box::new(move |_, _| Some(picked.clone()))), ..Default::default() };
        let mut app = SoundApp::new(engine, None, services);
        crate::menus::invoke_menu(&mut app, "file.bounce_movie", "File > Bounce Movie...");
        let mut h = Harness::builder()
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, true);
            })
            .with_size(vec2(1000.0, 700.0))
            .build_ui_state(
                |ui, app| {
                    crate::bounce::step(app, ui.ctx());
                    show(app, ui.ctx());
                },
                app,
            );
        h.run_steps(3);
        for (label, choice) in [("Picture codec", "H.264"), ("Picture bitrate mode", "Target bitrate")] {
            h.get_by_role_and_label(egui::Role::ComboBox, label).focus();
            h.run_steps(1);
            h.key_press(egui::Key::Enter);
            h.run_steps(2);
            h.get_by_label(choice).click();
            h.run_steps(2);
        }
        h.get_by_role_and_label(egui::Role::SpinButton, "Target (kbit/s)").set_value_accesskit(96.0);
        h.run_steps(2);
        h.get_by_label("Browse…").click();
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::Button, "Bounce").click();
        h.run_steps(60);
        assert!(output.is_file(), "{}", h.state().ui.status);
        let bytes = std::fs::read(output).unwrap();
        let movie = soundcraft_video::isobmff::open(&bytes).unwrap();
        assert!(movie.tracks.iter().any(|track| matches!(track.codec(), Some(CodecConfig::Avc(_))) && track.samples.len() == 8));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn bounce_movie_dialog_signals_the_chosen_rec709_range() {
        use egui_kittest::{Harness, kittest::Queryable};
        use soundcraft_video::isobmff::ColorInfo;
        struct Scratch(std::path::PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let dir = Scratch(soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "sc-movie-color-dialog").unwrap());
        let input = dir.0.join("Source.mp4");
        let output = dir.0.join("Rec709-full.mov");
        std::fs::write(&input, soundcraft_video::synth::h264_mp4(8, 2).unwrap()).unwrap();
        let picked = output.clone();
        let mut engine = Engine::default();
        engine.session_mut().frame_rate = soundcraft_time::FrameRate::Fps24;
        engine.execute("file.import_video", &json!({"path":input,"import_audio":false})).unwrap();
        let services = crate::Services { pick_save: Some(Box::new(move |_, _| Some(picked.clone()))), ..Default::default() };
        let mut app = SoundApp::new(engine, None, services);
        crate::menus::invoke_menu(&mut app, "file.bounce_movie", "File > Bounce Movie...");
        let mut h = Harness::builder()
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, true);
            })
            .with_size(vec2(1000.0, 700.0))
            .build_ui_state(
                |ui, app| {
                    crate::bounce::step(app, ui.ctx());
                    show(app, ui.ctx());
                },
                app,
            );
        h.run_steps(3);
        for (label, choice) in [("Picture codec", "H.264"), ("Video color space", "Rec.709 full range")] {
            h.get_by_role_and_label(egui::Role::ComboBox, label).focus();
            h.run_steps(1);
            h.key_press(egui::Key::Enter);
            h.run_steps(2);
            h.get_by_label(choice).click();
            h.run_steps(2);
        }
        h.get_by_label("Browse…").click();
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::Button, "Bounce").click();
        h.run_steps(60);
        assert!(output.is_file(), "{}", h.state().ui.status);
        let bytes = std::fs::read(output).unwrap();
        let movie = soundcraft_video::isobmff::open(&bytes).unwrap();
        assert!(movie.tracks.iter().any(|track| {
            track
                .entries
                .first()
                .and_then(|entry| entry.video.as_ref())
                .is_some_and(|video| video.color == Some(ColorInfo::Nclx { primaries: 1, transfer: 1, matrix: 1, full_range: true }))
        }));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn midi_import_dialog_keeps_named_markers_at_their_musical_positions() {
        use egui_kittest::{Harness, kittest::Queryable};
        use soundcraft_midi::{PPQ, Smf, write_smf};

        let markers = std::env::temp_dir().join(format!("sc-midi-markers-{}.mid", std::process::id()));
        let smf = Smf { markers: vec![(0, "Pickup".into()), (3 * i64::from(PPQ), "Chorus".into())], ..Default::default() };
        std::fs::write(&markers, write_smf(&smf).unwrap()).unwrap();
        let picked = markers.clone();
        let services = crate::Services { pick_open: Some(Box::new(move |_, _| Some(picked.clone()))), ..Default::default() };
        let mut app = SoundApp::new(Engine::default(), None, services);
        crate::menus::invoke_menu(&mut app, "file.import_midi", "File > Import > MIDI...");
        let mut h = Harness::builder()
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, true);
            })
            .with_size(vec2(1000.0, 700.0))
            .build_ui_state(|ui, app| show(app, ui.ctx()), app);
        h.run_steps(3);
        h.get_by_label("Browse…").click();
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::CheckBox, "Import MIDI markers").focus();
        h.run_steps(2);
        h.key_press(egui::Key::Space);
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::Button, "OK").click();
        h.run_steps(3);

        let engine = &mut h.state_mut().engine;
        assert!(engine.session().tracks.is_empty());
        let initial = engine.session().markers.clone();
        assert_eq!(initial.iter().map(|m| (m.name.as_str(), m.start)).collect::<Vec<_>>(), [("Pickup", 0), ("Chorus", 72_000)]);
        assert!(initial.iter().all(|marker| soundcraft_engine::cmd::marker_is_musical(engine.session(), marker.id)));
        let again = engine.execute("file.import_midi", &json!({"path": markers, "markers": true})).unwrap();
        assert_eq!(again["markers"], json!([]));
        assert_eq!(&engine.session().markers, &initial);
        engine.execute("event.tempo", &json!({"at": 0, "bpm": 60})).unwrap();
        let current = &engine.session().markers;
        assert_eq!(
            current.iter().map(|m| (m.name.as_str(), m.start, m.id)).collect::<Vec<_>>(),
            [("Pickup", 0, initial[0].id), ("Chorus", 144_000, initial[1].id)]
        );
        std::fs::remove_file(markers).unwrap();
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn video_import_dialog_uses_the_chosen_track_and_audio_setting() {
        use egui_kittest::{Harness, kittest::Queryable};
        use soundcraft_model::{ChannelFormat, TrackKind};

        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        let fixture = Fixture(std::env::temp_dir().join(format!("sc-video-import-dialog-{}.mov", std::process::id())));
        std::fs::write(&fixture.0, soundcraft_video::synth::mjpeg_pcm_mov(4).unwrap()).unwrap();
        let picked = fixture.0.clone();
        let mut engine = Engine::default();
        let first = engine.session_mut().add_track(TrackKind::Video, ChannelFormat::Mono, Some("First picture"));
        let second = engine.session_mut().add_track(TrackKind::Video, ChannelFormat::Mono, Some("Second picture"));
        let services = crate::Services { pick_open: Some(Box::new(move |_, _| Some(picked.clone()))), ..Default::default() };
        let mut app = SoundApp::new(engine, None, services);
        crate::menus::invoke_menu(&mut app, "file.import_video", "File > Import > Video...");
        let mut h = Harness::builder()
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, true);
            })
            .with_size(vec2(1000.0, 700.0))
            .build_ui_state(|ui, app| show(app, ui.ctx()), app);
        h.run_steps(3);
        h.get_by_label("Browse…").click();
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::ComboBox, "Destination video track").click();
        h.run_steps(2);
        h.get_by_label("Second picture").click();
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::CheckBox, "Include movie audio").focus();
        h.run_steps(2);
        h.key_press(egui::Key::Space);
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::Button, "Import").focus();
        h.run_steps(2);
        h.key_press(egui::Key::Enter);
        h.run_steps(2);

        assert!(h.state().dialogs.open_name().is_none());
        let s = h.state().engine.session();
        assert_eq!(s.tracks.len(), 2);
        assert!(s.track(first).unwrap().clips().is_empty());
        assert!(s.track(second).unwrap().clips()[0].video_source().is_some());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn video_import_dialog_can_replace_a_chosen_active_playlist() {
        use egui_kittest::{Harness, kittest::Queryable};
        use soundcraft_model::{ChannelFormat, TrackKind};

        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        let fixture = Fixture(std::env::temp_dir().join(format!("sc-replace-picture-dialog-{}.mov", std::process::id())));
        std::fs::write(&fixture.0, soundcraft_video::synth::mjpeg_pcm_mov(4).unwrap()).unwrap();
        let picked = fixture.0.clone();
        let mut engine = Engine::default();
        let track = engine.session_mut().add_track(TrackKind::Video, ChannelFormat::Mono, Some("Picture edit"));
        engine.execute("file.import_video", &json!({"path":fixture.0,"track":track,"import_audio":false})).unwrap();
        engine.execute("track.playlist_duplicate", &json!({"track":track,"name":"Alternate"})).unwrap();
        engine.execute("track.playlist_select", &json!({"track":track,"index":0})).unwrap();
        let original = engine.session().track(track).unwrap().clone();
        let original_id = original.clips()[0].id;
        let services = crate::Services { pick_open: Some(Box::new(move |_, _| Some(picked.clone()))), ..Default::default() };
        let mut app = SoundApp::new(engine, None, services);
        crate::menus::invoke_menu(&mut app, "file.import_video", "File > Import > Video...");
        let mut h = Harness::builder()
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, true);
            })
            .with_size(vec2(1000.0, 700.0))
            .build_ui_state(|ui, app| show(app, ui.ctx()), app);
        h.run_steps(3);
        h.get_by_label("Browse…").click();
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::ComboBox, "Destination video track").click();
        h.run_steps(2);
        h.get_by_label("Picture edit").click();
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::CheckBox, "Replace active picture playlist").focus();
        h.run_steps(2);
        h.key_press(egui::Key::Space);
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::Button, "Import").click();
        h.run_steps(2);
        let state = h.state().engine.session();
        assert_eq!(state.tracks.len(), 1);
        let new = state.track(track).unwrap();
        assert_eq!(new.clips().len(), 1);
        assert_ne!(new.clips()[0].id, original_id);
        assert_eq!(new.playlists[1], original.playlists[1]);
        assert!(h.state_mut().engine.undo());
        assert_eq!(h.state().engine.session().track(track).unwrap(), &original);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn video_import_dialog_switches_between_embedded_timecode_and_an_explicit_position() {
        use egui_kittest::{Harness, kittest::Queryable};

        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        let fixture = Fixture(std::env::temp_dir().join(format!("sc-picture-timecode-dialog-{}.mov", std::process::id())));
        let clock = soundcraft_video::isobmff::TimecodeConfig { timescale: 25, frame_duration: 1, frames_per_second: 25, ..Default::default() };
        let source_frame = 25 * (3600 + 12) + 7;
        std::fs::write(&fixture.0, soundcraft_video::synth::mjpeg_timecode_mov(5, clock, source_frame).unwrap()).unwrap();
        let picked = fixture.0.clone();
        let mut engine = Engine::default();
        engine.session_mut().timecode_start = engine.session().sample_rate.samples(3600.0);
        let services = crate::Services { pick_open: Some(Box::new(move |_, _| Some(picked.clone()))), ..Default::default() };
        let mut app = SoundApp::new(engine, None, services);
        crate::menus::invoke_menu(&mut app, "file.import_video", "File > Import > Video...");
        let mut h = Harness::builder()
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, true);
            })
            .with_size(vec2(1000.0, 700.0))
            .build_ui_state(|ui, app| show(app, ui.ctx()), app);
        h.run_steps(3);
        h.get_by_label("Browse…").click();
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::CheckBox, "Use embedded movie timecode").focus();
        h.run_steps(2);
        h.key_press(egui::Key::Space);
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::Button, "Import").click();
        h.run_steps(2);
        let session = h.state().engine.session();
        assert_eq!(session.tracks[0].clips()[0].start, session.sample_rate.samples(12.0 + 7.0 / 25.0));

        let app = h.state_mut();
        crate::menus::invoke_menu(app, "file.import_video", "File > Import > Video...");
        h.run_steps(3);
        h.get_by_label("Browse…").click();
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::TextInput, "Timeline position").focus();
        h.run_steps(2);
        h.event(egui::Event::Text("20000".into()));
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::Button, "Import").click();
        h.run_steps(2);
        let clips = h.state().engine.session().tracks[0].clips();
        assert_eq!(clips.len(), 2);
        assert_eq!(clips[0].start, 20_000);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn video_import_dialog_accepts_multiple_files_and_a_keyboard_entered_gap() {
        use egui_kittest::{Harness, kittest::Queryable};

        // The in-tree encoder creates each source without importing an external asset.
        struct Files(std::path::PathBuf);
        impl Drop for Files {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let folder = Files(std::env::temp_dir().join(format!("sc-batch-video-dialog-{}", std::process::id())));
        std::fs::create_dir_all(&folder.0).unwrap();
        let paths: Vec<_> = ["Third", "First", "Second"]
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let path = folder.0.join(format!("{name}.mov"));
                std::fs::write(&path, soundcraft_video::synth::mjpeg_mov(3 + i).unwrap()).unwrap();
                path
            })
            .collect();
        let services = crate::Services {
            pick_open_many: Some(Box::new(move |purpose| {
                assert_eq!(purpose, "file.import_video");
                paths.clone()
            })),
            ..Default::default()
        };
        let mut app = SoundApp::new(Engine::default(), None, services);
        crate::menus::invoke_menu(&mut app, "file.import_video", "File > Import > Video...");
        let mut h = Harness::builder()
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, true);
            })
            .with_size(vec2(1000.0, 700.0))
            .build_ui_state(|ui, app| show(app, ui.ctx()), app);
        h.run_steps(3);
        h.get_by_label("Browse…").click();
        h.run_steps(2);
        for name in ["Third.mov", "First.mov", "Second.mov"] {
            h.get_by_role_and_label(egui::Role::Label, name);
        }
        h.get_by_role_and_label(egui::Role::TextInput, "Gap between clips (seconds)").focus();
        h.run_steps(2);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.event(egui::Event::Text("1".into()));
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::Button, "Import").focus();
        h.run_steps(2);
        h.key_press(egui::Key::Enter);
        h.run_steps(2);
        assert!(h.state().dialogs.open_name().is_none());
        let engine = &h.state().engine;
        let clips = engine.session().tracks[0].clips();
        assert_eq!(clips.iter().map(|clip| clip.name.as_str()).collect::<Vec<_>>(), ["Third", "First", "Second"]);
        assert!(clips.windows(2).all(|pair| pair[1].start - pair[0].range().end == engine.session().sample_rate.samples(1.0)));
        assert_eq!(engine.undo_history().len(), 1);
    }

    #[test]
    fn feet_frames_rate_changes_spot_and_the_film_counter_without_changing_smpte() {
        use egui_kittest::{Harness, kittest::Queryable};
        use soundcraft_model::{ChannelFormat, Clip, FileFormat, TrackKind};
        use soundcraft_time::{FrameRate, TimeFormat};

        let mut e = Engine::default();
        let s = e.session_mut();
        s.frame_rate = FrameRate::Fps29_97;
        s.edit.main_counter = TimeFormat::FeetFrames;
        let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Film reference"));
        let buffer = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.0; 4_800]] };
        let source = soundcraft_engine::io::add_source(s, "Reference", buffer, None, FileFormat::Wav);
        let clip = s.new_clip_id();
        soundcraft_engine::edit::place_clip(s, track, Clip::audio(clip, "Reference", source, 0, 0, 4_800));
        let app = SoundApp::new(e, None, crate::Services::default());
        let mut h = Harness::builder()
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, true);
            })
            .with_size(vec2(1000.0, 700.0))
            .build_ui_state(|ui, app: &mut SoundApp| show(app, ui.ctx()), app);
        let counter_at = 28_800_000;
        let smpte = h.state().engine.session().format_timeline_position(counter_at, TimeFormat::Timecode);
        let mut film_labels = Vec::new();
        for (choice, expected) in [("24 fps", 32_000_000), ("23.976 fps", 32_032_000)] {
            let app = h.state_mut();
            assert!(app.dialogs.open_for_command(&app.engine, "setup.session"));
            h.run_steps(3);
            h.get_by_role_and_label(egui::Role::ComboBox, "Feet+Frames rate").focus();
            h.run_steps(1);
            h.key_press(egui::Key::Enter);
            h.run_steps(2);
            h.get_by_label(choice).click();
            h.run_steps(2);
            h.get_by_role_and_label(egui::Role::Button, "OK").click();
            h.run_steps(3);
            let s = h.state().engine.session();
            assert_eq!(s.frame_rate, FrameRate::Fps29_97);
            assert_eq!(s.format_timeline_position(counter_at, TimeFormat::Timecode), smpte);
            film_labels.push(s.format_timeline_position(counter_at, TimeFormat::FeetFrames));
            let spot = crate::dialogs::spot::Spot::clips(s, vec![clip], None, 0).unwrap();
            h.state_mut().dialogs.set(Dialog::Spot(spot));
            h.run_steps(3);
            h.event(egui::Event::Text("1000+00".into()));
            h.run_steps(2);
            h.get_by_role_and_label(egui::Role::Button, "OK").click();
            h.run_steps(3);
            assert_eq!(h.state().engine.session().find_clip(clip).unwrap().1.start, expected);
        }
        assert_ne!(film_labels[0], film_labels[1]);
    }

    #[test]
    fn session_setup_can_change_the_stereo_pan_depth() {
        use egui_kittest::{Harness, kittest::Queryable};
        let mut app = SoundApp::new(Engine::default(), None, crate::Services::default());
        assert!(app.dialogs.open_for_command(&app.engine, "setup.session"));
        let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(vec2(1000.0, 700.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
        h.run_steps(3);
        h.get_by_role_and_label(egui::Role::ComboBox, "Stereo pan depth").click();
        h.run_steps(2);
        h.get_by_label("-6 dB").click();
        h.run_steps(2);
        h.get_by_label("OK").click();
        h.run_steps(2);
        assert_eq!(soundcraft_model::stereo_pan_depth(&h.state().engine.session().edit), Some(-6.0));
    }

    #[test]
    fn session_setup_displays_the_latest_reported_total_mix_delay() {
        use egui_kittest::{Harness, kittest::Queryable};
        let mut app = SoundApp::new(Engine::default(), None, crate::Services::default());
        assert!(app.dialogs.open_for_command(&app.engine, "setup.session"));
        let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(vec2(1000.0, 700.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
        h.run_steps(3);
        assert!(h.query_by_label("Total mix delay").is_some());
        assert!(h.query_by_label("Unavailable").is_some());

        for samples in [480, 240, 0] {
            h.state_mut().meter_snapshot.output_delay_samples = Some(samples);
            h.run_steps(2);
            assert!(h.query_by_label(&format!("{samples} samples")).is_some());
        }
    }

    #[test]
    fn session_setup_toggles_bus_and_raw_input_meter_timing_independently() {
        use egui_kittest::{Harness, kittest::Queryable};
        use soundcraft_model::meter_timing::MeterTiming;
        let _palette = crate::theme::lock_test_palette();
        let app = SoundApp::new(Engine::default(), None, crate::Services::default());
        let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(vec2(1000.0, 750.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
        let timing = |app: &SoundApp| MeterTiming::of(&app.engine.session().edit);
        assert_eq!(timing(h.state()), MeterTiming::default());
        for (label, expected) in [
            ("Align Bus Meters to Output", MeterTiming { busses: true, inputs: false }),
            ("Align Input Meters to Output", MeterTiming { busses: true, inputs: true }),
            ("Align Bus Meters to Output", MeterTiming { busses: false, inputs: true }),
        ] {
            let app = h.state_mut();
            assert!(app.dialogs.open_for_command(&app.engine, "setup.session"));
            h.run_steps(3);
            h.get_by_role_and_label(egui::Role::CheckBox, label).click();
            h.run_steps(2);
            h.get_by_label("OK").click();
            h.run_steps(2);
            assert_eq!(timing(h.state()), expected);
        }
    }

    /// Opens and settles the dialog for a chosen desktop operating system.
    fn tracks_dialog(os: egui::os::OperatingSystem) -> (egui::Context, SoundApp) {
        let ctx = egui::Context::default();
        ctx.set_os(os);
        crate::fonts::install(&ctx, true);
        let mut app = SoundApp::new(Engine::default(), None, crate::Services::default());
        assert!(app.dialogs.open_for_command(&app.engine, "track.new"));
        for _ in 0..3 {
            dialog_frame(&ctx, &mut app, vec![]);
        }
        (ctx, app)
    }

    /// Runs one dialog frame with synthetic input events.
    fn dialog_frame(ctx: &egui::Context, app: &mut SoundApp, events: Vec<egui::Event>) {
        let raw =
            egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(1600.0, 1000.0))), events, ..Default::default() };
        let mut output = ctx.run_ui(raw, |ui| {
            crate::shortcuts::handle(app, ui.ctx());
            show(app, ui.ctx());
        });
        output.textures_delta.clear();
    }

    /// Constructs one non-repeating key-press event for dialog tests.
    fn key(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }
    }

    /// Returns every editable value from the active New Tracks row.
    fn track_fields(app: &SoundApp) -> (u32, &str, &str, &str, &str) {
        match app.dialogs.open.as_ref().unwrap() {
            Dialog::NewTracks(tracks) => {
                let row = tracks.active_row().unwrap();
                (row.count, &row.format, &row.kind, &row.timebase, &row.name)
            }
            other => panic!("unexpected dialog: {other:?}"),
        }
    }

    /// Opening selects the count, and bare arrows adjust it within its bounds.
    #[test]
    fn new_tracks_focus_selects_count_and_arrows_clamp_it() {
        let (ctx, mut app) = tracks_dialog(egui::os::OperatingSystem::Mac);
        dialog_frame(&ctx, &mut app, vec![egui::Event::Text("7".into())]);
        assert_eq!(track_fields(&app).0, 7, "typing must replace the selected initial value");
        dialog_frame(&ctx, &mut app, vec![key(egui::Key::ArrowUp, egui::Modifiers::NONE)]);
        assert_eq!(track_fields(&app).0, 8);
        dialog_frame(&ctx, &mut app, vec![key(egui::Key::ArrowDown, egui::Modifiers::NONE)]);
        assert_eq!(track_fields(&app).0, 7);
        if let Some(Dialog::NewTracks(tracks)) = &mut app.dialogs.open {
            tracks.rows[0].count = 128;
        }
        dialog_frame(&ctx, &mut app, vec![key(egui::Key::ArrowUp, egui::Modifiers::NONE)]);
        assert_eq!(track_fields(&app).0, 128);
        if let Some(Dialog::NewTracks(tracks)) = &mut app.dialogs.open {
            tracks.rows[0].count = 1;
        }
        dialog_frame(&ctx, &mut app, vec![key(egui::Key::ArrowDown, egui::Modifiers::NONE)]);
        assert_eq!(track_fields(&app).0, 1);
    }

    /// macOS command-arrow families edit format, type and timebase without changing count.
    #[test]
    fn new_tracks_mac_chords_change_settings_without_changing_count() {
        for ctrl in [false, true] {
            let (ctx, mut app) = tracks_dialog(egui::os::OperatingSystem::Mac);
            let cmd = egui::Modifiers { command: true, mac_cmd: true, ctrl, ..Default::default() };
            dialog_frame(&ctx, &mut app, vec![key(egui::Key::ArrowRight, cmd)]);
            assert_eq!(track_fields(&app), (1, "Stereo", "audio", "samples", "Audio"));
            dialog_frame(&ctx, &mut app, vec![key(egui::Key::ArrowLeft, cmd)]);
            assert_eq!(track_fields(&app).1, "Mono");
            dialog_frame(&ctx, &mut app, vec![key(egui::Key::ArrowLeft, cmd)]);
            assert_eq!(track_fields(&app).1, soundcraft_model::ChannelFormat::ALL.last().unwrap().label());
            dialog_frame(&ctx, &mut app, vec![key(egui::Key::ArrowRight, cmd)]);
            dialog_frame(&ctx, &mut app, vec![key(egui::Key::ArrowDown, cmd)]);
            assert_eq!(track_fields(&app), (1, "Mono", "aux", "samples", "Aux"));
            dialog_frame(&ctx, &mut app, vec![key(egui::Key::ArrowUp, cmd)]);
            assert_eq!(track_fields(&app).2, "audio");
            dialog_frame(&ctx, &mut app, vec![key(egui::Key::ArrowUp, cmd)]);
            assert_eq!(track_fields(&app).2, "video");
            dialog_frame(&ctx, &mut app, vec![key(egui::Key::ArrowDown, cmd)]);
            assert_eq!(track_fields(&app).4, "Audio");
            assert!(app.engine.session().tracks.is_empty());
        }
        let (ctx, mut app) = tracks_dialog(egui::os::OperatingSystem::Mac);
        let cmd_alt = egui::Modifiers { command: true, mac_cmd: true, alt: true, ..Default::default() };
        for (arrow, expected) in [(egui::Key::ArrowDown, "ticks"), (egui::Key::ArrowUp, "samples")] {
            dialog_frame(&ctx, &mut app, vec![key(arrow, cmd_alt)]);
            assert_eq!(track_fields(&app).3, expected);
            assert_eq!(track_fields(&app).0, 1);
            assert_eq!(track_fields(&app).2, "audio");
        }
    }

    /// Type changes update default names while preserving names entered by the user.
    #[test]
    fn new_tracks_type_changes_preserve_custom_names() {
        let (ctx, mut app) = tracks_dialog(egui::os::OperatingSystem::Mac);
        if let Some(Dialog::NewTracks(tracks)) = &mut app.dialogs.open {
            tracks.rows[0].name = "Dialogue cinema".into();
        }
        let cmd = egui::Modifiers { command: true, mac_cmd: true, ..Default::default() };
        dialog_frame(&ctx, &mut app, vec![key(egui::Key::ArrowDown, cmd)]);
        assert_eq!(track_fields(&app).4, "Dialogue cinema");
        let mut row = new_tracks::NewTrackRow::default();
        row.set_kind(soundcraft_model::TrackKind::Instrument, crate::localization::Language::English);
        assert_eq!(row.name, "Inst");
        row.name = "Foley".into();
        row.set_kind(soundcraft_model::TrackKind::Aux, crate::localization::Language::English);
        assert_eq!(row.name, "Foley");
    }

    #[test]
    fn automatic_track_names_follow_two_display_languages_and_keep_custom_unicode() {
        use crate::localization::Language;
        let custom = "世界 · Violão";
        // The draft shows the localized base. Session creation numbers reserved English track names.
        for (language, english_only, draft_name, track_name) in [
            (Language::PortugueseBrazil, false, "Áudio", "Áudio"),
            (Language::SimplifiedChinese, false, "音频", "音频"),
            (Language::PortugueseBrazil, true, "Audio", "Audio 1"),
            (Language::SimplifiedChinese, true, "Audio", "Audio 1"),
        ] {
            let (ctx, mut app) = tracks_dialog(egui::os::OperatingSystem::Nix);
            app.ui.language = language;
            app.ui.english_automatic_names = english_only;
            dialog_frame(&ctx, &mut app, vec![]);
            assert_eq!(track_fields(&app).4, draft_name);
            let add = egui::Modifiers { command: true, ctrl: true, shift: true, ..Default::default() };
            dialog_frame(&ctx, &mut app, vec![key(egui::Key::ArrowDown, add)]);
            let Some(Dialog::NewTracks(draft)) = &mut app.dialogs.open else { panic!("missing New Tracks dialog") };
            assert_eq!(draft.rows[1].name, draft_name);
            draft.rows[1].name = custom.into();
            dialog_frame(&ctx, &mut app, vec![key(egui::Key::Enter, egui::Modifiers::NONE)]);
            let names: Vec<_> = app.engine.session().tracks.iter().map(|track| track.name.as_str()).collect();
            assert_eq!(names, [track_name, custom]);
            let reloaded: crate::UiState = serde_json::from_value(serde_json::to_value(&app.ui).unwrap()).unwrap();
            assert_eq!(reloaded.english_automatic_names, english_only);
        }
    }

    /// Enter creates, while Escape cancels even when both keys arrive in one frame.
    #[test]
    fn new_tracks_enter_creates_and_escape_cancels_on_each_platform() {
        for os in [egui::os::OperatingSystem::Mac, egui::os::OperatingSystem::Windows, egui::os::OperatingSystem::Nix] {
            let (ctx, mut app) = tracks_dialog(os);
            dialog_frame(&ctx, &mut app, vec![egui::Event::Text("3".into())]);
            dialog_frame(&ctx, &mut app, vec![key(egui::Key::Enter, egui::Modifiers::NONE)]);
            assert!(app.dialogs.open.is_none());
            assert_eq!(app.engine.session().tracks.len(), 3);
            assert!(app.engine.session().markers.is_empty(), "Enter must not add a background marker");
            assert!(app.dialogs.open_for_command(&app.engine, "track.new"));
            dialog_frame(&ctx, &mut app, vec![]);
            dialog_frame(&ctx, &mut app, vec![key(egui::Key::Escape, egui::Modifiers::NONE)]);
            assert!(app.dialogs.open.is_none());
            assert_eq!(app.engine.session().tracks.len(), 3);
            assert!(app.dialogs.open_for_command(&app.engine, "track.new"));
            dialog_frame(&ctx, &mut app, vec![]);
            dialog_frame(&ctx, &mut app, vec![key(egui::Key::Enter, egui::Modifiers::NONE), key(egui::Key::Escape, egui::Modifiers::NONE)]);
            assert!(app.dialogs.open.is_none());
            assert_eq!(app.engine.session().tracks.len(), 3, "Escape must cancel a simultaneous Enter");
        }
    }

    /// Row shortcuts change the form without submitting when Enter arrives in the same frame.
    #[test]
    fn new_tracks_row_shortcuts_take_precedence_over_simultaneous_enter() {
        let (ctx, mut app) = tracks_dialog(egui::os::OperatingSystem::Mac);
        let rows = egui::Modifiers { command: true, mac_cmd: true, shift: true, ..Default::default() };
        dialog_frame(&ctx, &mut app, vec![key(egui::Key::ArrowUp, rows), key(egui::Key::Enter, egui::Modifiers::NONE)]);
        let Some(Dialog::NewTracks(tracks)) = &app.dialogs.open else { panic!("missing New Tracks dialog") };
        assert_eq!(tracks.rows.len(), 1, "the last row cannot be removed");
        assert!(app.engine.session().tracks.is_empty());

        dialog_frame(&ctx, &mut app, vec![key(egui::Key::ArrowDown, rows), key(egui::Key::Enter, egui::Modifiers::NONE)]);
        let Some(Dialog::NewTracks(tracks)) = &app.dialogs.open else { panic!("missing New Tracks dialog") };
        assert_eq!(tracks.rows.len(), 2);
        assert!(app.engine.session().tracks.is_empty());

        dialog_frame(&ctx, &mut app, vec![key(egui::Key::ArrowUp, rows), key(egui::Key::Enter, egui::Modifiers::NONE)]);
        let Some(Dialog::NewTracks(tracks)) = &app.dialogs.open else { panic!("missing New Tracks dialog") };
        assert_eq!(tracks.rows.len(), 1);
        assert!(app.engine.session().tracks.is_empty());
    }

    /// Escape prevents a simultaneous Enter from starting a background bounce.
    #[test]
    fn simultaneous_enter_and_escape_does_not_start_a_bounce() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx, true);
        let mut app = SoundApp::new(soundcraft_engine::demo::demo_engine(), None, crate::Services::default());
        assert!(app.dialogs.open_for_command(&app.engine, "file.bounce_mix"));
        for _ in 0..3 {
            dialog_frame(&ctx, &mut app, vec![]);
        }
        dialog_frame(&ctx, &mut app, vec![key(egui::Key::Enter, egui::Modifiers::NONE), key(egui::Key::Escape, egui::Modifiers::NONE)]);
        assert!(app.dialogs.open.is_none());
        assert!(app.bounce.is_none());
    }

    /// Escape prevents a simultaneous Save from scheduling the deferred session action.
    #[test]
    fn simultaneous_save_and_escape_does_not_continue_after_saving() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx, true);
        let mut app = SoundApp::new(soundcraft_engine::demo::demo_engine(), None, crate::Services::default());
        let tracks = app.engine.session().tracks.len();
        app.dialogs.open = Some(Dialog::SaveChanges { then: ("session.close".into(), json!({})) });
        for _ in 0..3 {
            dialog_frame(&ctx, &mut app, vec![]);
        }
        dialog_frame(&ctx, &mut app, vec![key(egui::Key::Enter, egui::Modifiers::NONE), key(egui::Key::Escape, egui::Modifiers::NONE)]);
        assert!(app.dialogs.open.is_none());
        assert!(app.dialogs.after_save.is_none());
        assert_eq!(app.engine.session().tracks.len(), tracks);
    }

    /// Windows and Linux chords cover every editable field and row action.
    #[test]
    fn new_tracks_windows_and_linux_chords_cover_every_field_and_row_action() {
        for os in [egui::os::OperatingSystem::Windows, egui::os::OperatingSystem::Nix] {
            let (ctx, mut app) = tracks_dialog(os);
            let ctrl = egui::Modifiers { command: true, ctrl: true, ..Default::default() };

            dialog_frame(&ctx, &mut app, vec![key(egui::Key::ArrowRight, ctrl)]);
            assert_eq!(track_fields(&app).1, "Stereo");
            dialog_frame(&ctx, &mut app, vec![key(egui::Key::ArrowLeft, ctrl)]);
            assert_eq!(track_fields(&app).1, "Mono");
            dialog_frame(&ctx, &mut app, vec![key(egui::Key::ArrowDown, ctrl)]);
            assert_eq!(track_fields(&app).2, "aux");
            dialog_frame(&ctx, &mut app, vec![key(egui::Key::ArrowUp, ctrl)]);
            assert_eq!(track_fields(&app).2, "audio");

            let ctrl_alt = egui::Modifiers { alt: true, ..ctrl };
            dialog_frame(&ctx, &mut app, vec![key(egui::Key::ArrowDown, ctrl_alt)]);
            assert_eq!(track_fields(&app).3, "ticks");
            dialog_frame(&ctx, &mut app, vec![key(egui::Key::ArrowUp, ctrl_alt)]);
            assert_eq!(track_fields(&app).3, "samples");

            for alt in [false, true] {
                let rows = egui::Modifiers { shift: true, alt, ..ctrl };
                dialog_frame(&ctx, &mut app, vec![key(egui::Key::ArrowDown, rows)]);
                let Some(Dialog::NewTracks(tracks)) = &app.dialogs.open else { panic!("missing dialog") };
                assert_eq!(tracks.rows.len(), 2);
                dialog_frame(&ctx, &mut app, vec![key(egui::Key::ArrowUp, rows)]);
                let Some(Dialog::NewTracks(tracks)) = &app.dialogs.open else { panic!("missing dialog") };
                assert_eq!(tracks.rows.len(), 1);
            }

            let Some(Dialog::NewTracks(tracks)) = &mut app.dialogs.open else { panic!("missing dialog") };
            tracks.rows[0].kind = "video".into();
            tracks.rows[0].timebase = "ticks".into();
            dialog_frame(&ctx, &mut app, vec![key(egui::Key::ArrowRight, ctrl), key(egui::Key::ArrowUp, ctrl_alt)]);
            assert_eq!(track_fields(&app).1, "Mono", "Video has no format control");
            assert_eq!(track_fields(&app).3, "ticks", "Video has no timebase control");
        }
    }

    /// A name that is not valid Unicode is not opened under a lossy rendering (another file): the
    /// status line names its bytes.
    #[cfg(unix)]
    #[test]
    fn non_unicode_paths_are_reported_not_mangled() {
        use std::os::unix::ffi::OsStrExt;
        assert_eq!(unicode(std::path::Path::new("/a/café.wav")), Ok("/a/café.wav"));
        let latin1 = std::path::Path::new(std::ffi::OsStr::from_bytes(b"/a/caf\xe9.scraft"));
        assert_eq!(unicode(latin1), Err(NotUnicode(latin1.to_path_buf())));
        let mut app = SoundApp::new(Engine::default(), None, crate::Services::default());
        open_path(&mut app, latin1);
        assert_eq!(app.ui.status, r#""/a/caf\xE9.scraft" is not valid Unicode"#);
        assert!(app.engine.path.is_none() && app.dialogs.open.is_none());
    }

    #[test]
    fn file_commands_get_path_prompts_with_sensible_names() {
        let e = soundcraft_engine::demo::demo_engine();
        let mut d = Dialogs::default();
        for (id, ext) in [("file.export_sibelius", ".musicxml"), ("file.export_clip_groups", ".scgrp")] {
            assert!(takes_path(id), "{id}");
            assert!(d.open_for_command(&e, id), "{id}");
            match d.open.take() {
                Some(Dialog::PathPrompt { cmd, path, key, .. }) => {
                    assert_eq!(cmd, id);
                    assert_eq!(key, "path");
                    assert!(path.ends_with(ext), "{path}");
                }
                other => panic!("{id}: {other:?}"),
            }
        }
        // Optional-path commands run directly.
        assert!(!takes_path("file.send_to_sibelius"));
        assert!(!takes_path("edit.copy"));
        assert!(d.open_for_command(&e, "file.score_setup"));
        assert!(matches!(d.open, Some(Dialog::ScoreSetup { bars_per_system: 4, .. })));
    }

    #[test]
    fn clip_unloop_opens_unloop_and_sends_the_chosen_mode() {
        let mut e = soundcraft_engine::demo::demo_engine();
        let mut d = Dialogs::default();
        e.execute("edit.select_none", &json!({})).unwrap();
        assert!(!d.open_for_command(&e, "clip.unloop"));
        let track = e.session().track_by_name("Snare").unwrap().id;
        let clip = e.session().track(track).unwrap().clips()[0].id;
        e.execute("edit.select", &json!({"clips": [clip.0]})).unwrap();
        assert!(!d.open_for_command(&e, "clip.unloop"), "a clip that is not looped opens no dialog");
        assert!(d.open.is_none());
        e.execute("clip.loop", &json!({"clip": clip.0, "count": 3})).unwrap();
        e.execute("edit.select", &json!({"clips": [clip.0]})).unwrap();
        assert!(d.open_for_command(&e, "clip.unloop"));
        assert_eq!(d.open_name(), Some("unloop"));
        let Some(Dialog::Unloop { clips }) = d.open.take() else { panic!("Unloop… did not open the Unloop dialog") };
        assert_eq!(clips, vec![clip]);
        let count = |e: &Engine| e.session().track(track).map_or(0, |t| t.clips().len());
        let before = count(&e);
        let (cmd, params) = unloop_action(&clips, false);
        assert_eq!(params["mode"], "flatten");
        e.execute(&cmd, &params).unwrap();
        assert_eq!(count(&e), before, "Flatten keeps every iteration");
        assert!(e.session().track(track).unwrap().clips().iter().all(|c| c.loop_id.is_none()));
        e.execute("edit.undo", &json!({})).unwrap();
        let (cmd, params) = unloop_action(&clips, true);
        assert_eq!(params["mode"], "remove");
        e.execute(&cmd, &params).unwrap();
        assert_eq!(count(&e), before - 2, "Remove keeps only the source clip");
    }

    #[test]
    fn unloop_without_a_looped_clip_keeps_the_pending_save_action() {
        let mut e = soundcraft_engine::demo::demo_engine();
        let mut d = Dialogs { after_save: Some(("app.quit".into(), json!({}))), ..Dialogs::default() };
        let clip = e.session().track_by_name("Snare").unwrap().clips()[0].id;
        e.execute("edit.select", &json!({"clips": [clip.0]})).unwrap();
        assert!(!d.open_for_command(&e, "clip.unloop"));
        assert!(d.after_save.is_some(), "an Unloop that opens nothing must not drop the action waiting on Save");
    }

    #[test]
    fn replacing_the_session_closes_dialogs_that_hold_its_ids() {
        let mut app = SoundApp::new(soundcraft_engine::demo::demo_engine(), None, crate::Services::default());
        app.dialogs.set(Dialog::Unloop { clips: vec![ClipId(1)] });
        app.document_replaced();
        assert!(app.dialogs.open.is_none(), "Unloop must not act on clips of the new session");
        app.dialogs.set(Dialog::ClearClips { clips: vec![ClipId(1)], sources: Vec::new(), message: String::new() });
        app.document_replaced();
        assert!(app.dialogs.open.is_none());
        assert!(app.dialogs.open_for_command(&app.engine, "track.group"));
        app.document_replaced();
        assert!(app.dialogs.open.is_none(), "Create Group must not group tracks of the new session");
        assert!(app.dialogs.open_for_command(&app.engine, "session.new"));
        app.document_replaced();
        assert_eq!(app.dialogs.open_name(), Some("new_session"), "a dialog without session ids stays open");
    }

    #[test]
    fn clip_rename_opens_the_rename_dialog_for_the_selected_clip() {
        let mut e = soundcraft_engine::demo::demo_engine();
        let mut d = Dialogs::default();
        e.execute("edit.select_none", &json!({})).unwrap();
        assert!(!d.open_for_command(&e, "clip.rename"));
        let clip = e.session().track_by_name("Kick").unwrap().clips()[0].clone();
        e.execute("edit.select", &json!({"clips": [clip.id.0]})).unwrap();
        assert!(d.open_for_command(&e, "clip.rename"));
        assert!(matches!(d.open, Some(Dialog::RenameClip { id, ref name }) if id == clip.id && *name == clip.name));
    }

    #[test]
    fn speed_ramp_menu_opens_the_window_and_its_choices_reach_the_engine() {
        let mut app = SoundApp::new(Engine::default(), None, crate::Services::default());
        crate::menus::invoke_menu(&mut app, "audiosuite.process", "AudioSuite > Pitch Shift > Vari-Fi");
        assert_eq!(app.ui.audiosuite.as_deref(), Some("speed_ramp"));
        // Renders the Kick clip with `params` and returns its new length and samples.
        let render = |params: Value| {
            let mut e = soundcraft_engine::demo::demo_engine();
            let clip = e.session().track_by_name("Kick").unwrap().clips()[0].id;
            e.execute("audiosuite.process", &json!({"process": "speed_ramp", "params": params, "clips": [clip.0]})).unwrap();
            let c = e.session().track_by_name("Kick").unwrap().clips()[0].clone();
            (c.length, e.session().pool.get(c.source().unwrap()).unwrap().buffer.channels.clone())
        };
        let defaults: serde_json::Map<String, Value> = SPEED_RAMP_CHOICES.iter().map(|(id, _, d, _)| (id.to_string(), json!(d))).collect();
        let (length, audio) = render(Value::Object(defaults));
        assert!(render(json!({})) == (length, audio.clone()), "the window's defaults are the engine's");
        let (extended, _) = render(json!({"selection": 1.0}));
        assert_eq!(extended, (length as f64 * 1.5).round() as i64, "Extend makes the clip 150 % long");
        let (_, fast) = render(json!({"change": 1.0}));
        assert_ne!(fast, audio, "Speed Up renders a different ramp");
        let (_, unfaded) = render(json!({"fades": 0.0}));
        assert_ne!(unfaded, audio, "Fades Off renders without the fade");
    }

    #[test]
    fn tempo_change_dialog_runs_a_real_command_at_its_position() {
        let (cmd, params) = tempo_change_action(96_000, 133.5, BeatUnit::QUARTER);
        assert!(soundcraft_engine::command_specs().iter().any(|c| c.id == cmd), "{cmd} is not a command");
        assert_eq!(params["at"], 96_000);
        assert_eq!(params["bpm"], 133.5);
    }

    #[test]
    fn strip_silence_buttons_send_strip_extract_and_separate() {
        let mut e = soundcraft_engine::demo::demo_engine();
        let kick = e.session().track_by_name("Kick").unwrap().id;
        let end = e.session().content_end();
        e.execute("edit.select", &json!({"tracks": [kick.0], "start": 0, "end": end})).unwrap();
        let mut d = Dialogs::default();
        assert!(d.open_for_command(&e, "edit.strip_silence"));
        let Some(Dialog::StripSilence { threshold, min_ms, pre_ms, post_ms }) = d.open.take() else {
            panic!("Strip Silence did not open its dialog")
        };
        let values = [threshold, min_ms, pre_ms, post_ms];
        let clips = |e: &Engine| e.session().track(kick).unwrap().clips().iter().map(|c| (c.start, c.end())).collect::<Vec<_>>();
        let covered = |c: &[(i64, i64)]| c.iter().map(|(a, b)| b - a).sum::<i64>();
        let before = clips(&e);
        let mut run = |mode: &str| {
            let (cmd, params) = strip_silence_action(mode, values, &StripNames::default());
            assert_eq!(params["mode"], mode);
            e.execute(&cmd, &params).unwrap();
            let after = clips(&e);
            e.execute("edit.undo", &json!({})).unwrap();
            after
        };
        let (strip, extract, separate) = (run("strip"), run("extract"), run("separate"));
        assert!(separate.len() > before.len(), "Separate cuts the clips");
        assert_eq!(covered(&separate), covered(&before), "Separate keeps all the audio");
        assert!(!strip.is_empty() && !extract.is_empty());
        assert_eq!(covered(&strip) + covered(&extract), covered(&before), "Strip and Extract keep opposite parts");
    }

    #[test]
    fn strip_silence_sends_the_naming_scheme_only_with_a_name() {
        let values = [-48.0, 50.0, 5.0, 20.0];
        let (_, plain) = strip_silence_action("strip", values, &StripNames::default());
        assert!(plain.get("name").is_none() && plain.get("suffix").is_none());
        let names = StripNames { name: "SFX".into(), number: 23, zeros: 1, suffix: ".Reel1".into() };
        let (cmd, params) = strip_silence_action("separate", values, &names);
        assert_eq!((params["name"].clone(), params["number"].clone(), params["zeros"].clone()), (json!("SFX"), json!(23), json!(1)));
        assert_eq!(params["suffix"], ".Reel1");
        let mut e = soundcraft_engine::demo::demo_engine();
        let kick = e.session().track_by_name("Kick").unwrap().id;
        let end = e.session().content_end();
        e.execute("edit.select", &json!({"tracks": [kick.0], "start": 0, "end": end})).unwrap();
        e.execute(&cmd, &params).unwrap();
        let named: Vec<String> = e.session().track(kick).unwrap().clips().iter().map(|c| c.name.clone()).collect();
        assert!(named.len() > 1);
        assert_eq!(named[..2], ["SFX023.Reel1", "SFX024.Reel1"]);
    }

    #[test]
    fn clear_question_is_assembled_in_portuguese() {
        let _scope = crate::localization::enter(crate::localization::Language::PortugueseBrazil);
        let mut e = soundcraft_engine::demo::demo_engine();
        let kick = e.session().sources.iter().find(|f| f.name == "Kick").map(|f| f.id).unwrap();
        let kick_clips: Vec<ClipId> = e.session().clips_using(kick).map(|c| c.id).collect();
        let message = |d: &Dialogs| match &d.open {
            Some(Dialog::ClearClips { message, .. }) => message.clone(),
            other => panic!("{other:?}"),
        };
        let mut d = Dialogs::default();
        assert!(d.open_clear(&e, kick_clips, vec![kick]));
        let combined = message(&d);
        assert_eq!(combined, "Remover 3 clipes e 1 arquivo da sessão?");
        e.session_mut().sources.iter_mut().for_each(|f| f.unsaved = false);
        assert!(d.open_clear(&e, vec![], vec![kick]));
        assert_eq!(
            message(&d),
            "Remover o arquivo \"Kick\" da sessão? Ele é usado por 3 clipes na linha do tempo, que também serão removidos. O arquivo permanece no disco."
        );
    }

    #[test]
    fn clear_always_asks_and_names_the_timeline_clips_that_go_too() {
        let mut e = soundcraft_engine::demo::demo_engine();
        let file = |e: &Engine, name: &str| e.session().sources.iter().find(|f| f.name == name).map(|f| f.id).unwrap();
        let (kick, hats) = (file(&e, "Kick"), file(&e, "Hats"));
        let kick_clips: Vec<ClipId> = e.session().clips_using(kick).map(|c| c.id).collect();
        let snare = e.session().track_by_name("Snare").unwrap().clips()[0].id;
        let message = |d: &Dialogs| match &d.open {
            Some(Dialog::ClearClips { message, .. }) => message.clone(),
            other => panic!("{other:?}"),
        };
        let mut d = Dialogs::default();
        assert!(!d.open_for_command(&e, "clip.clear"));
        e.execute("edit.select", &json!({"clips": [snare]})).unwrap();
        assert!(d.open_for_command(&e, "clip.clear"));
        assert_eq!(message(&d), "Remove the clip \"Snare\" from the session?");
        e.execute("edit.select", &json!({"sources": [kick]})).unwrap();
        assert!(d.open_for_command(&e, "clip.clear"));
        assert!(matches!(&d.open, Some(Dialog::ClearClips { clips, sources, .. }) if clips.is_empty() && *sources == vec![kick]));
        assert_eq!(message(&d), "Remove the file \"Kick\" from the session? It is used by 3 clips on the timeline, which are removed too.");
        assert!(d.open_clear(&e, kick_clips.clone(), vec![kick]));
        assert_eq!(message(&d), "Remove 3 clips and 1 file from the session?");
        assert!(d.open_clear(&e, kick_clips, vec![kick, hats]));
        assert_eq!(message(&d), "Remove 3 clips and 2 files from the session? \"Hats\" is used by a clip on the timeline, which is removed too.");
        e.session_mut().sources.iter_mut().for_each(|f| f.unsaved = false);
        assert!(d.open_clear(&e, vec![], vec![kick, hats]));
        assert_eq!(
            message(&d),
            "Remove 2 files from the session? They are used by 4 clips on the timeline, which are removed too. The files stay on disk."
        );
    }

    #[test]
    fn clip_loop_opens_clip_looping_for_the_selected_clip() {
        let mut e = soundcraft_engine::demo::demo_engine();
        let mut d = Dialogs::default();
        e.execute("edit.select_none", &json!({})).unwrap();
        assert!(!d.open_for_command(&e, "clip.loop"));
        let clip = e.session().track_by_name("Kick").unwrap().clips()[0].clone();
        e.execute("edit.select", &json!({"clips": [clip.id.0]})).unwrap();
        assert!(d.open_for_command(&e, "clip.loop"));
        assert_eq!(d.open_name(), Some("clip_looping"));
        let Some(Dialog::Loop { by, count, length, format, start, filled, crossfade }) = &d.open else { panic!("{:?}", d.open) };
        assert_eq!((*by, *count, *start), (LoopBy::Count, 4, clip.start));
        assert!(crossfade.as_ref().is_some_and(|fade| !fade.enabled));
        assert_eq!(*format, e.session().edit.main_counter);
        // OK on the untouched field loops exactly four times, whatever its text rounds to.
        let sent = loop_params(e.session(), LoopBy::Length, *count, length, *format, *start, filled);
        assert_eq!(sent, Some(json!({"length": clip.length * 4})));
    }

    #[test]
    fn loop_length_reads_a_duration_in_every_time_format() {
        let e = soundcraft_engine::demo::demo_engine();
        let s = e.session();
        let start = s.sample_rate.samples(3.0);
        for format in soundcraft_time::TimeFormat::ALL {
            for len in [s.sample_rate.samples(2.0), s.sample_rate.samples(7.5)] {
                let text = soundcraft_time::format_length(start, len, format, s.sample_rate, &s.tempo, s.timebase_rate(format));
                assert_eq!(loop_length(s, &text, format, start), Some(len), "{format:?} {text}");
            }
        }
        let bars = soundcraft_time::TimeFormat::BarsBeats;
        assert_eq!(loop_length(s, "1| 0| 000", bars, start), loop_length(s, "1", bars, start));
        assert_eq!(loop_length(s, "-1| 0| 000", bars, start), None);
        assert_eq!(loop_length(s, "two bars", bars, start), None);
    }

    #[test]
    fn clip_looping_sends_the_chosen_option() {
        let e = soundcraft_engine::demo::demo_engine();
        let s = e.session();
        let samples = soundcraft_time::TimeFormat::Samples;
        let filled = ("0:01.000".to_string(), 48_001);
        let send = |by, length: &str| loop_params(s, by, 3, length, samples, 0, &filled);
        assert_eq!(send(LoopBy::Count, ""), Some(json!({"count": 3})));
        assert_eq!(send(LoopBy::Length, "4800"), Some(json!({"length": 4800})));
        assert_eq!(send(LoopBy::Length, "0:01.000"), Some(json!({"length": 48_001})));
        assert_eq!(send(LoopBy::Length, "0"), None);
        assert_eq!(send(LoopBy::Length, "soon"), None);
        assert_eq!(send(LoopBy::Fill, "soon"), Some(json!({"fill": true})));
        assert!(soundcraft_engine::command_specs().iter().any(|c| c.id == "clip.loop"));
    }
}
