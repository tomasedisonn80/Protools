//! Compatibility facade for SoundCraft's shared session document crate.
//!
//! Engine and UI adapters depend on this name, while the wire schema, JSON reader/writer,
//! validation, and bundle format live in `craft-scraft-format`.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

pub use craft_scraft_format::*;

/// Session edit flag for globally bypassing automation playback and pass writing.
pub const AUTOMATION_SUSPENDED: &str = "automation.suspended";

mod bar_numbering;
mod conductor;
mod midi_input;
mod waveform;

pub use bar_numbering::SessionPosition;
pub use conductor::{BeatRhythm, BeatUnit, MeterClick, TempoNotation, TrackPitch};

pub use midi_input::MidiInput;
pub use waveform::{TRACK_WAVEFORM_SCALE_PREFIX, reset_track_waveform_scales, set_track_waveform_scale, track_waveform_scale};
