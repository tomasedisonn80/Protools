//! Compatibility facade for SoundCraft's shared session document crate.
//!
//! Engine and UI adapters depend on this name, while the wire schema, JSON reader/writer,
//! validation, and bundle format live in `craft-scraft-format`.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

pub use craft_scraft_format::*;

/// Session edit flag for globally bypassing automation playback and pass writing.
pub const AUTOMATION_SUSPENDED: &str = "automation.suspended";

/// Session setting and supported center gains for stereo panners.
pub const STEREO_PAN_DEPTH: &str = "mix.stereo_pan_depth_db";
pub const STEREO_PAN_DEPTHS: [f64; 4] = [0.0, -3.0, -4.5, -6.0];

pub fn stereo_pan_depth(edit: &EditState) -> Option<f64> {
    edit.values.get(STEREO_PAN_DEPTH).copied().filter(|depth| STEREO_PAN_DEPTHS.contains(depth))
}

/// How a stereo track's two panners follow the one being moved.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum StereoPanLink {
    #[default]
    Independent,
    Together,
    Opposite,
}

impl StereoPanLink {
    pub const ALL: [Self; 3] = [Self::Independent, Self::Together, Self::Opposite];

    pub fn id(self) -> &'static str {
        match self {
            Self::Independent => "independent",
            Self::Together => "together",
            Self::Opposite => "opposite",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.id() == id)
    }

    fn value(self) -> f64 {
        match self {
            Self::Independent => 0.0,
            Self::Together => 1.0,
            Self::Opposite => 2.0,
        }
    }
}

fn stereo_pan_link_key(track: TrackId) -> String {
    format!("mix.pan_link.{}", track.0)
}

pub fn stereo_pan_link(edit: &EditState, track: TrackId) -> StereoPanLink {
    match edit.value(&stereo_pan_link_key(track), 0.0).round() as i32 {
        1 => StereoPanLink::Together,
        2 => StereoPanLink::Opposite,
        _ => StereoPanLink::Independent,
    }
}

pub fn set_stereo_pan_link(edit: &mut EditState, track: TrackId, mode: StereoPanLink) {
    if mode == StereoPanLink::Independent {
        edit.values.remove(&stereo_pan_link_key(track));
    } else {
        edit.values.insert(stereo_pan_link_key(track), mode.value());
    }
}

/// ACN names in channel order. Loudspeaker paths have no Ambisonic components.
pub fn ambisonic_component_labels(format: ChannelFormat) -> impl ExactSizeIterator<Item = String> {
    let count = if format.is_ambisonic() { format.channels() } else { 0 };
    (0..count).map(|component| format!("ACN {component}"))
}

pub mod audio_pull;
mod automation_lanes;
mod bar_numbering;
mod beat_anchors;
pub mod clip_gain;
pub mod clip_group;
pub mod clip_repair;
pub mod clock_override;
mod conductor;
pub mod console;
pub mod delivery_groups;
pub mod drum_pattern;
pub mod drum_samples;
pub mod elastic_playback;
pub mod fade_link;
pub mod freeze;
pub mod header_selection;
pub mod linear_timecode;
pub mod multi_mono;

/// Automation categories the operator can disarm independently during a live write pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutomationWriteType {
    Volume,
    Pan,
    Mute,
    SendLevel,
    SendPan,
    SendMute,
    Plugin,
}

impl AutomationWriteType {
    pub const ALL: [Self; 7] = [Self::Volume, Self::Pan, Self::Mute, Self::SendLevel, Self::SendPan, Self::SendMute, Self::Plugin];

    pub const fn id(self) -> &'static str {
        match self {
            Self::Volume => "volume",
            Self::Pan => "pan",
            Self::Mute => "mute",
            Self::SendLevel => "send_level",
            Self::SendPan => "send_pan",
            Self::SendMute => "send_mute",
            Self::Plugin => "plugin",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::SendLevel => "send level",
            Self::SendPan => "send pan",
            Self::SendMute => "send mute",
            _ => self.id(),
        }
    }

    pub const fn disarmed_flag(self) -> &'static str {
        match self {
            Self::Volume => "automation.enable.volume.off",
            Self::Pan => "automation.enable.pan.off",
            Self::Mute => "automation.enable.mute.off",
            Self::SendLevel => "automation.enable.send_level.off",
            Self::SendPan => "automation.enable.send_pan.off",
            Self::SendMute => "automation.enable.send_mute.off",
            Self::Plugin => "automation.enable.plugin.off",
        }
    }
}

pub mod hardware_insert;
pub mod io_paths;
pub mod linear_timecode_input;
pub mod meter_timing;
pub mod metering;
pub mod metronome;
mod midi_external_monitor;
mod midi_input;
mod midi_program;
pub mod object_presentation;
pub mod output_fanout;
pub mod playlist_generation;
pub mod playlist_lane;
pub mod plugin_aux;
pub mod preamp;
pub mod recording;
pub mod renderer_inputs;
pub mod renderer_monitor;
pub mod renderer_returns;
pub mod route_color;
pub mod side_contribution;
pub mod sidechain;
pub mod source_timestamp;
pub mod spatial_cluster;
pub mod surround_automation;
pub mod surround_divergence;
pub mod surround_height;
pub mod surround_path;
mod timeline_axis;
pub mod tracking_dsp;
mod transport_step;
mod waveform;

pub use automation_lanes::{AUTOMATION_LANE_PREFIX, AutomationLaneAccess, automation_lane_enabled, automation_lane_flag};
pub use bar_numbering::{FeetFramesRate, SessionPosition, parse_timeline_duration};
pub use beat_anchors::{BeatAnchor, BeatAnchors};
pub use conductor::{BeatRhythm, BeatUnit, MeterClick, TempoNotation, TrackPitch};

pub use midi_external_monitor::{MidiExternalMonitor, midi_external_monitor, set_midi_external_monitor};
pub use midi_input::{MidiInput, midi_thru_enabled, set_midi_thru_enabled};
pub use midi_program::{MidiProgramOutput, midi_program_output, set_midi_program_output};
pub use timeline_axis::{MUSICAL_TIMELINE, TimelineAxis, TimelineScale};
pub use transport_step::TransportStep;
pub use waveform::{TRACK_WAVEFORM_SCALE_PREFIX, reset_track_waveform_scales, set_track_waveform_scale, track_waveform_scale};

/// Stored track write protection. It does not suspend read playback or prevent explicit edits.
pub const AUTOMATION_WRITE_SAFE_PREFIX: &str = "automation.track_safe.";

pub fn automation_write_safe_flag(track: TrackId) -> String {
    format!("{AUTOMATION_WRITE_SAFE_PREFIX}{}", track.0)
}

/// Read the track's protection without allocating a key in the mixer callback.
pub fn automation_write_safe(edit: &EditState, track: TrackId) -> bool {
    use std::io::Write;

    let mut bytes = [0; AUTOMATION_WRITE_SAFE_PREFIX.len() + 20];
    let mut remainder = bytes.as_mut_slice();
    if write!(remainder, "{AUTOMATION_WRITE_SAFE_PREFIX}{}", track.0).is_err() {
        return false;
    }
    let remaining = remainder.len();
    let len = bytes.len() - remaining;
    std::str::from_utf8(&bytes[..len]).is_ok_and(|key| edit.flag(key))
}

/// Protected Write tracks keep reading their stored volume instead of using the write fader.
pub fn automation_volume_reads(edit: &EditState, track: &Track) -> bool {
    track.mixer.automation_mode.reads()
        && (track.mixer.automation_mode != AutomationMode::Write || automation_write_safe(edit, track.id))
        && !edit.flag(AUTOMATION_SUSPENDED)
        && automation_lane_enabled(edit, AutomationLaneAccess::Read, track.id, &AutoParam::Volume)
}

/// Volume trim uses the session format's reserved automation address.
pub const VOLUME_TRIM_PARAM_ID: &str = "plugin:255:trim";

pub fn volume_trim_param() -> AutoParam {
    AutoParam::Plugin { slot: u8::MAX, param: "trim".into() }
}

pub fn volume_trim_lane(track: &Track) -> Option<&AutomationLane> {
    track.automation.iter().find(|lane| matches!(&lane.param, AutoParam::Plugin { slot: u8::MAX, param } if param == "trim"))
}

pub const VOLUME_COMPOSITE_VIEW: &str = "volume_composite";

pub fn track_has_volume_trim(track: &Track) -> bool {
    !matches!(track.kind, TrackKind::Video | TrackKind::Folder | TrackKind::Vca)
}

pub fn volume_trim_fader(track: &Track) -> bool {
    track.mixer.automation_mode == AutomationMode::Trim && track_has_volume_trim(track)
}

pub fn volume_trim_writes(edit: &EditState, track: &Track) -> bool {
    volume_trim_fader(track)
        && !track.inactive
        && !automation_write_safe(edit, track.id)
        && !edit.flag(AUTOMATION_SUSPENDED)
        && !edit.flag(AutomationWriteType::Volume.disarmed_flag())
        && automation_lane_enabled(edit, AutomationLaneAccess::Write, track.id, &volume_trim_param())
}

/// Send trim uses reserved lane addresses immediately below the main trim address.
pub fn send_trim_param(slot: usize) -> AutoParam {
    AutoParam::Plugin { slot: send_trim_address(slot), param: "trim".into() }
}

pub fn send_trim_param_id(slot: usize) -> String {
    format!("plugin:{}:trim", send_trim_address(slot))
}

fn send_trim_address(slot: usize) -> u8 {
    u8::MAX - 1 - slot.min(SEND_SLOTS - 1) as u8
}

pub fn send_trim_slot(param: &AutoParam) -> Option<usize> {
    let AutoParam::Plugin { slot, param } = param else { return None };
    let send = usize::from((u8::MAX - 1).checked_sub(*slot)?);
    (param == "trim" && send < SEND_SLOTS).then_some(send)
}

pub fn send_trim_lane(track: &Track, slot: usize) -> Option<&AutomationLane> {
    track.automation.iter().find(|lane| send_trim_slot(&lane.param) == Some(slot))
}

pub fn send_trim_writes(session: &Session, track: &Track, slot: usize) -> bool {
    use AutomationWriteType::SendLevel;
    volume_trim_fader(track)
        && !track.inactive
        && !automation_write_safe(&session.edit, track.id)
        && !session.edit.flag(AUTOMATION_SUSPENDED)
        && !session.edit.flag(SendLevel.disarmed_flag())
        && automation_lane_enabled(&session.edit, AutomationLaneAccess::Write, track.id, &send_trim_param(slot))
        && !session.edit.flag(&inactive_send_flag(track.id, slot))
        && track
            .mixer
            .sends
            .get(slot)
            .and_then(Option::as_ref)
            .is_some_and(|send| matches!(&send.target, Route::Bus(bus) if session.bus(*bus).is_some()))
}

const VCA_RIDE_COMPENSATE_PREFIX: &str = "automation.vca_ride.";
const VCA_RIDE_MONITOR_PREFIX: &str = "automation.vca_monitor.";

pub fn vca_ride_flag(track: TrackId) -> String {
    format!("{VCA_RIDE_COMPENSATE_PREFIX}{}", track.0)
}

/// Put the current effective target into a temporary monitor session.
pub fn set_vca_monitor_level(edit: &mut EditState, track: TrackId, db: f32) {
    edit.values.insert(format!("{VCA_RIDE_MONITOR_PREFIX}{}", track.0), f64::from(db));
}

pub fn vca_monitor_level(edit: &EditState, track: TrackId) -> Option<f32> {
    use std::io::Write;
    let mut bytes = [0; VCA_RIDE_MONITOR_PREFIX.len() + 20];
    let mut remainder = bytes.as_mut_slice();
    write!(remainder, "{VCA_RIDE_MONITOR_PREFIX}{}", track.0).ok()?;
    let remaining = remainder.len();
    let key = std::str::from_utf8(&bytes[..bytes.len() - remaining]).ok()?;
    edit.values.get(key).filter(|db| db.is_finite()).map(|db| *db as f32)
}

/// Prefix shared by the saved arms for one insert slot on a track.
pub fn plugin_automation_arm_prefix(track: TrackId, slot: usize) -> String {
    format!("automation.plugin_arm.{}.{slot}.", track.0)
}

/// The saved arm for a single parameter. Playback independently reads any existing lane.
pub fn plugin_automation_arm_flag(track: TrackId, slot: usize, param: &str) -> String {
    format!("{}{param}", plugin_automation_arm_prefix(track, slot))
}

/// The saved write protection for an insert, moved and cleared with that slot's arms.
pub fn plugin_automation_protected_flag(track: TrackId, slot: usize) -> String {
    format!("{}:write_protected", plugin_automation_arm_prefix(track, slot))
}

/// Whether an eligible insert control can write when the operator moves it during playback.
pub fn plugin_automation_write_enabled(edit: &EditState, track: &Track, insert: &Insert, slot: usize, param: &str) -> bool {
    !track.inactive
        && !automation_write_safe(edit, track.id)
        && insert.active
        && !insert.bypass
        && matches!(track.mixer.automation_mode, AutomationMode::Write | AutomationMode::Touch | AutomationMode::Latch | AutomationMode::TouchLatch)
        && !edit.flag(AUTOMATION_SUSPENDED)
        && !edit.flag(AutomationWriteType::Plugin.disarmed_flag())
        && !edit.flag(&plugin_automation_protected_flag(track.id, slot))
        && edit.flag(&plugin_automation_arm_flag(track.id, slot, param))
        && automation_lane_enabled(edit, AutomationLaneAccess::Write, track.id, &AutoParam::Plugin { slot: slot as u8, param: param.into() })
}

/// Session flag for the built-in group's same-type Mix links.
pub const ALL_MIX_GROUP_ACTIVE: &str = "track.groups.all_mix";
/// Suppress linked mix, edit and playlist gestures while retaining individual group enables.
pub const GROUPS_SUSPENDED: &str = "track.groups.suspended";

/// Basic Mix controls a group can link independently.
pub const CORE_MIX_GROUP_ATTRIBUTES: [&str; 4] = ["volume", "mute", "solo", "record"];
/// Opt-in link for corresponding stereo or mono panners.
pub const MIX_GROUP_PAN_ATTRIBUTE: &str = "pan";

/// Mix-group attributes for linking each send fader by slot.
pub const SEND_LEVEL_GROUP_ATTRIBUTES: [&str; SEND_SLOTS] = [
    "send_level:a",
    "send_level:b",
    "send_level:c",
    "send_level:d",
    "send_level:e",
    "send_level:f",
    "send_level:g",
    "send_level:h",
    "send_level:i",
    "send_level:j",
];

/// Mix-group attributes for linking compatible insert controls by slot.
pub const INSERT_PARAM_GROUP_ATTRIBUTES: [&str; INSERT_SLOTS] = [
    "insert_param:a",
    "insert_param:b",
    "insert_param:c",
    "insert_param:d",
    "insert_param:e",
    "insert_param:f",
    "insert_param:g",
    "insert_param:h",
    "insert_param:i",
    "insert_param:j",
];

/// The automation drawn in the track's edit lane. Aux, Master and VCA show volume by default.
pub fn shown_automation(track: &Track) -> Option<AutoParam> {
    if track.view == VOLUME_COMPOSITE_VIEW {
        return None;
    }
    AutoParam::parse(&track.view).or_else(|| matches!(track.kind, TrackKind::Master | TrackKind::Aux | TrackKind::Vca).then_some(AutoParam::Volume))
}

/// Send lanes retain slot identity independently of the current route assignment.
pub fn send_automation_slot(param: &AutoParam) -> Option<usize> {
    match param {
        AutoParam::SendLevel(slot) | AutoParam::SendPan(slot) | AutoParam::SendMute(slot) => Some(usize::from(*slot)),
        _ => send_trim_slot(param),
    }
}

const IGNORE_REPORTED_DELAY_PREFIX: &str = "mix.delay.ignore_reported.";

pub fn ignore_reported_delay_flag(track: TrackId) -> String {
    format!("{IGNORE_REPORTED_DELAY_PREFIX}{}", track.0)
}

/// Tracks whose processor delays are excluded from compensation, without allocating flag keys.
pub fn ignored_reported_delays(edit: &EditState) -> impl Iterator<Item = TrackId> + '_ {
    use std::ops::Bound::{Included, Unbounded};
    edit.flags
        .range::<str, _>((Included(IGNORE_REPORTED_DELAY_PREFIX), Unbounded))
        .map_while(|flag| flag.strip_prefix(IGNORE_REPORTED_DELAY_PREFIX))
        .filter_map(|value| value.parse().ok().map(TrackId))
}

const FORCE_MONITOR_COMPENSATION_PREFIX: &str = "mix.delay.force_monitor.";

pub fn force_monitor_compensation_flag(track: TrackId) -> String {
    format!("{FORCE_MONITOR_COMPENSATION_PREFIX}{}", track.0)
}

/// Armed audio tracks whose live monitor path keeps its normal mix alignment.
pub fn forced_monitor_compensation(edit: &EditState) -> impl Iterator<Item = TrackId> + '_ {
    use std::ops::Bound::{Included, Unbounded};
    edit.flags
        .range::<str, _>((Included(FORCE_MONITOR_COMPENSATION_PREFIX), Unbounded))
        .map_while(|flag| flag.strip_prefix(FORCE_MONITOR_COMPENSATION_PREFIX))
        .filter_map(|value| value.parse().ok().map(TrackId))
}

/// Maximum samples in one mixer's compensation delay line.
pub const MAX_DELAY_COMPENSATION_SAMPLES: i32 = 1 << 20;
const DELAY_OFFSET_PREFIX: &str = "mix.delay.manual.";
const DELAY_OFFSET_BYPASS_PREFIX: &str = "mix.delay.manual_bypass.";

pub fn supports_manual_delay(kind: TrackKind) -> bool {
    !matches!(kind, TrackKind::Master | TrackKind::Vca)
}

fn clamp_manual_delay(samples: f64) -> i32 {
    let max = f64::from(MAX_DELAY_COMPENSATION_SAMPLES);
    if samples.is_finite() { samples.clamp(-max, max) as i32 } else { 0 }
}

pub fn manual_delay(edit: &EditState, track: TrackId) -> (i32, bool) {
    let samples = edit.values.get(&format!("{DELAY_OFFSET_PREFIX}{}", track.0)).map_or(0, |&samples| clamp_manual_delay(samples));
    let bypassed = edit.flag(&format!("{DELAY_OFFSET_BYPASS_PREFIX}{}", track.0));
    (samples, bypassed)
}

pub fn set_manual_delay(edit: &mut EditState, track: TrackId, samples: i32, bypassed: bool) {
    let key = format!("{DELAY_OFFSET_PREFIX}{}", track.0);
    if samples == 0 {
        edit.values.remove(&key);
    } else {
        edit.values.insert(key, f64::from(samples.clamp(-MAX_DELAY_COMPENSATION_SAMPLES, MAX_DELAY_COMPENSATION_SAMPLES)));
    }
    edit.set_flag(&format!("{DELAY_OFFSET_BYPASS_PREFIX}{}", track.0), bypassed);
}

pub fn manual_delay_offsets(edit: &EditState) -> impl Iterator<Item = (TrackId, i32)> + '_ {
    use std::ops::Bound::{Included, Unbounded};
    edit.values
        .range::<str, _>((Included(DELAY_OFFSET_PREFIX), Unbounded))
        .map_while(|(key, &samples)| key.strip_prefix(DELAY_OFFSET_PREFIX).map(|id| (id, samples)))
        .filter_map(|(id, samples)| Some((TrackId(id.parse().ok()?), clamp_manual_delay(samples))))
}

pub fn bypassed_manual_delays(edit: &EditState) -> impl Iterator<Item = TrackId> + '_ {
    use std::ops::Bound::{Included, Unbounded};
    edit.flags
        .range::<str, _>((Included(DELAY_OFFSET_BYPASS_PREFIX), Unbounded))
        .map_while(|flag| flag.strip_prefix(DELAY_OFFSET_BYPASS_PREFIX))
        .filter_map(|id| id.parse().ok().map(TrackId))
}

const INACTIVE_OUTPUT_PREFIX: &str = "mix.output.inactive.";
pub const INACTIVE_INPUT_PREFIX: &str = "mix.input.inactive.";
pub const SURROUND_LFE_ONLY_PREFIX: &str = "mix.surround.lfe_only.";

pub fn surround_lfe_only_flag(track: TrackId) -> String {
    format!("{SURROUND_LFE_ONLY_PREFIX}{track}")
}

/// Tracks that add an LFE feed while retaining the original stereo-to-layout pan.
pub fn surround_lfe_only_tracks(edit: &EditState) -> impl Iterator<Item = TrackId> + '_ {
    use std::ops::Bound::{Included, Unbounded};
    edit.flags
        .range::<str, _>((Included(SURROUND_LFE_ONLY_PREFIX), Unbounded))
        .map_while(|key| key.strip_prefix(SURROUND_LFE_ONLY_PREFIX))
        .filter_map(|id| id.parse().ok().map(TrackId))
}

pub fn inactive_input_flag(track: TrackId) -> String {
    format!("{INACTIVE_INPUT_PREFIX}{track}")
}

pub fn supports_input_deactivation(track: &Track) -> bool {
    match track.kind {
        TrackKind::Audio => matches!(track.mixer.input, Route::Hardware(_)),
        TrackKind::Aux | TrackKind::Folder => matches!(track.mixer.input, Route::Bus(_)),
        _ => false,
    }
}

/// Audio inputs switched off locally while retaining their assigned path.
pub fn inactive_inputs(edit: &EditState) -> impl Iterator<Item = TrackId> + '_ {
    use std::ops::Bound::{Included, Unbounded};
    edit.flags
        .range::<str, _>((Included(INACTIVE_INPUT_PREFIX), Unbounded))
        .map_while(|key| key.strip_prefix(INACTIVE_INPUT_PREFIX))
        .filter_map(|id| id.parse().ok().map(TrackId))
}

pub fn inactive_output_flag(track: TrackId) -> String {
    format!("{INACTIVE_OUTPUT_PREFIX}{}", track.0)
}

/// Existing main and bus assignments can be switched off independently of track processing.
pub fn supports_output_deactivation(track: &Track) -> bool {
    track.kind != TrackKind::Vca && matches!(track.mixer.output, Route::Main | Route::Bus(_))
}

/// Track outputs with a stored assignment that is temporarily disabled.
pub fn inactive_outputs(edit: &EditState) -> impl Iterator<Item = TrackId> + '_ {
    use std::ops::Bound::{Included, Unbounded};
    edit.flags
        .range::<str, _>((Included(INACTIVE_OUTPUT_PREFIX), Unbounded))
        .map_while(|flag| flag.strip_prefix(INACTIVE_OUTPUT_PREFIX))
        .filter_map(|id| id.parse().ok().map(TrackId))
}

const INACTIVE_SEND_PREFIX: &str = "mix.send.inactive.";

pub fn inactive_send_flag(track: TrackId, slot: usize) -> String {
    format!("{INACTIVE_SEND_PREFIX}{}.{slot}", track.0)
}

/// The deactivated send assignments, without allocating keys on the playback thread.
pub fn inactive_send_slots(edit: &EditState) -> impl Iterator<Item = (TrackId, usize)> + '_ {
    use std::ops::Bound::{Included, Unbounded};
    edit.flags.range::<str, _>((Included(INACTIVE_SEND_PREFIX), Unbounded)).map_while(|flag| flag.strip_prefix(INACTIVE_SEND_PREFIX)).filter_map(
        |flag| {
            let (track, slot) = flag.split_once('.')?;
            let slot: usize = slot.parse().ok()?;
            (slot < SEND_SLOTS).then_some((TrackId(track.parse().ok()?), slot))
        },
    )
}

const STEREO_SEND_LINK_PREFIX: &str = "mix.send.stereo_pan_link.";

pub fn stereo_send_pan_link_flag(track: TrackId, slot: usize) -> String {
    format!("{STEREO_SEND_LINK_PREFIX}{}.{slot}", track.0)
}

/// Explicit stereo links are separate from the existing surround-send pan inheritance so
/// projects saved before this control retain their stereo send positioning.
pub fn stereo_send_pan_links(edit: &EditState) -> impl Iterator<Item = (TrackId, usize)> + '_ {
    use std::ops::Bound::{Included, Unbounded};
    edit.flags
        .range::<str, _>((Included(STEREO_SEND_LINK_PREFIX), Unbounded))
        .map_while(|flag| flag.strip_prefix(STEREO_SEND_LINK_PREFIX))
        .filter_map(|flag| {
            let (track, slot) = flag.split_once('.')?;
            let slot: usize = slot.parse().ok()?;
            (slot < SEND_SLOTS).then_some((TrackId(track.parse().ok()?), slot))
        })
}

/// An Aux return can receive a direct send through its matching input bus, or through a new
/// bus when the input is unassigned. Inputs from hardware and other paths are left as assigned.
pub fn send_aux_destination_available(session: &Session, source: TrackId, target: &Track) -> bool {
    target.id != source
        && target.kind == TrackKind::Aux
        && !target.inactive
        && match target.mixer.input {
            Route::None => true,
            Route::Bus(bus) => session.bus(bus).is_some_and(|bus| bus.format == target.format),
            _ => false,
        }
}

/// A destination is free only when neither a send nor recorded automation occupies it.
pub fn send_transfer_destination_available(track: &Track, slot: usize) -> bool {
    !matches!(track.kind, TrackKind::Master | TrackKind::Vca | TrackKind::Video)
        && track.mixer.sends.get(slot).is_some_and(Option::is_none)
        && !track.automation.iter().any(|lane| send_automation_slot(&lane.param) == Some(slot) && !lane.points.is_empty())
}

/// Whether an input, output, or send on the track references this session bus.
pub fn track_uses_bus(track: &Track, bus: BusId) -> bool {
    let route = Route::Bus(bus);
    track.mixer.input == route || track.mixer.output == route || track.mixer.sends.iter().flatten().any(|send| send.target == route)
}

/// A send has one pan value, which the mixer applies to a mono signal feeding a stereo bus.
pub fn send_pan_width_compatible(track: &Track, destination: ChannelFormat) -> bool {
    track.channels() == 1 && destination == ChannelFormat::Stereo
}

/// Group attribute for linked selection of an available playlist at the same index.
pub const GROUP_PLAYLIST_ATTRIBUTE: &str = "playlists";
