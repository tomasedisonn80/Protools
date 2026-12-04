//! SoundCraft conductor settings stored alongside the shared tempo map.

use crate::soundcraft_time::{NoteValue, TICKS_PER_QUARTER};
use crate::{EditState, Session, TrackId};
use std::io::Write;

const TEMPO_UNIT: &str = "tempo.beat_unit.";
const CLICK_UNIT: &str = "meter.click_unit.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BeatRhythm {
    Straight,
    Dotted,
    Triplet,
}

/// A fixed note duration, independent of meter. Bars belong to the grid rather than to a beat unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BeatUnit {
    note: NoteValue,
    rhythm: BeatRhythm,
}

impl BeatUnit {
    pub const QUARTER: Self = Self { note: NoteValue::Quarter, rhythm: BeatRhythm::Straight };

    pub fn choices() -> impl Iterator<Item = Self> {
        NoteValue::ALL
            .into_iter()
            .filter(|note| *note != NoteValue::Bar)
            .flat_map(|note| [BeatRhythm::Straight, BeatRhythm::Dotted, BeatRhythm::Triplet].map(move |rhythm| Self { note, rhythm }))
    }

    pub fn note(self) -> NoteValue {
        self.note
    }

    pub fn rhythm(self) -> BeatRhythm {
        self.rhythm
    }

    pub fn ticks(self) -> i64 {
        let ticks = self.note.ticks();
        match self.rhythm {
            BeatRhythm::Straight => ticks,
            BeatRhythm::Dotted => ticks * 3 / 2,
            BeatRhythm::Triplet => ticks * 2 / 3,
        }
    }

    pub fn quarter_ratio(self) -> f64 {
        self.ticks() as f64 / TICKS_PER_QUARTER as f64
    }

    pub fn id(self) -> String {
        let denominator = TICKS_PER_QUARTER * 4 / self.note.ticks();
        let suffix = match self.rhythm {
            BeatRhythm::Straight => "",
            BeatRhythm::Dotted => ".",
            BeatRhythm::Triplet => "t",
        };
        format!("1/{denominator}{suffix}")
    }

    pub fn by_id(id: &str) -> Option<Self> {
        let fraction = id.trim().strip_prefix("1/")?;
        let (denominator, rhythm) = if let Some(d) = fraction.strip_suffix('.') {
            (d, BeatRhythm::Dotted)
        } else if let Some(d) = fraction.strip_suffix('t') {
            (d, BeatRhythm::Triplet)
        } else {
            (fraction, BeatRhythm::Straight)
        };
        let note = match denominator {
            "1" => NoteValue::Whole,
            "2" => NoteValue::Half,
            "4" => NoteValue::Quarter,
            "8" => NoteValue::Eighth,
            "16" => NoteValue::Sixteenth,
            "32" => NoteValue::ThirtySecond,
            "64" => NoteValue::SixtyFourth,
            _ => return None,
        };
        Some(Self { note, rhythm })
    }
}

pub trait TempoNotation {
    fn tempo_unit(&self, tick: i64) -> BeatUnit;
    fn set_tempo_unit(&mut self, tick: i64, unit: BeatUnit);
    fn relocate_tempo_units(&mut self, moves: &[(i64, i64)]);
}

impl TempoNotation for Session {
    fn tempo_unit(&self, tick: i64) -> BeatUnit {
        stored_unit(self, TEMPO_UNIT, tick).unwrap_or(BeatUnit::QUARTER)
    }

    fn set_tempo_unit(&mut self, tick: i64, unit: BeatUnit) {
        store_unit(self, TEMPO_UNIT, tick, (unit != BeatUnit::QUARTER).then_some(unit));
    }

    fn relocate_tempo_units(&mut self, moves: &[(i64, i64)]) {
        let units: Vec<_> = moves.iter().map(|(from, to)| (*to, self.tempo_unit(*from))).collect();
        for (from, _) in moves {
            self.set_tempo_unit(*from, BeatUnit::QUARTER);
        }
        for (to, unit) in units {
            self.set_tempo_unit(to, unit);
        }
    }
}

pub trait MeterClick {
    fn meter_click_unit(&self, tick: i64) -> Option<BeatUnit>;
    fn set_meter_click_unit(&mut self, tick: i64, unit: Option<BeatUnit>);
    fn relocate_meter_click_units(&mut self, moves: &[(i64, i64)]);
}

impl MeterClick for Session {
    fn meter_click_unit(&self, tick: i64) -> Option<BeatUnit> {
        stored_unit(self, CLICK_UNIT, tick)
    }

    fn set_meter_click_unit(&mut self, tick: i64, unit: Option<BeatUnit>) {
        store_unit(self, CLICK_UNIT, tick, unit);
    }

    fn relocate_meter_click_units(&mut self, moves: &[(i64, i64)]) {
        let units: Vec<_> = moves.iter().map(|(from, to)| (*to, self.meter_click_unit(*from))).collect();
        for (from, _) in moves {
            self.set_meter_click_unit(*from, None);
        }
        for (to, unit) in units {
            self.set_meter_click_unit(to, unit);
        }
    }
}

pub trait TrackPitch {
    fn track_unpitched(&self, track: TrackId) -> bool;
    fn set_track_unpitched(&mut self, track: TrackId, unpitched: bool);
}

impl TrackPitch for EditState {
    fn track_unpitched(&self, track: TrackId) -> bool {
        self.flag(&format!("track.unpitched.{}", track.0))
    }

    fn set_track_unpitched(&mut self, track: TrackId, unpitched: bool) {
        self.set_flag(&format!("track.unpitched.{}", track.0), unpitched);
    }
}

/// Read an optional beat value from existing session options. The key fits on the stack even on
/// the audio thread, and old sessions without the option keep the original behavior.
fn stored_unit(session: &Session, prefix: &str, tick: i64) -> Option<BeatUnit> {
    let mut buffer = [0; 64];
    let mut writer = &mut buffer[..];
    write!(writer, "{prefix}{tick}").ok()?;
    let len = 64 - writer.len();
    let key = std::str::from_utf8(&buffer[..len]).ok()?;
    let value = *session.edit.values.get(key)?;
    BeatUnit::choices().find(|unit| unit.ticks() as f64 == value)
}

fn store_unit(session: &mut Session, prefix: &str, tick: i64, unit: Option<BeatUnit>) {
    let key = format!("{prefix}{tick}");
    if let Some(unit) = unit {
        session.edit.values.insert(key, unit.ticks() as f64);
    } else {
        session.edit.values.remove(&key);
    }
}
