//! Notation: MIDI tracks laid out as measures of notes and rests, written as MusicXML
//! (File › Export › Sibelius, File › Send To › Sibelius) or engraved to SVG (File › Print Score).
//!
//! Notes are quantized to sixteenths. Each part is a sequence of chords split at note onsets,
//! note ends and bar lines. Per-pitch ties preserve the duration of each note, including
//! overlapping notes by default. A part can instead truncate those overlaps in the notation.
//! A chord keeps at most [`MAX_PITCHES_PER_CHORD`] pitches.

#[cfg(not(target_arch = "wasm32"))]
#[path = "score_print.rs"]
pub mod printing;

pub use craft_score::{Item, Measure, Part};
use soundcraft_model::{ClipContent, Session, TrackId, TrackKind};
use soundcraft_time::{NoteValue, TICKS_PER_QUARTER, TempoMap};

/// Ticks per score unit (a sixteenth).
const UNIT: i64 = TICKS_PER_QUARTER / 4;
/// Upper bound on engraved measures, so a hostile session cannot make a huge document.
const MAX_MEASURES: usize = 2000;
/// Upper bound on output size, so a hostile session cannot make a huge document.
const MAX_OUTPUT_BYTES: usize = 256 * 1024 * 1024; // 256 MiB
/// Upper bound on items per measure, so a hostile session cannot make a huge document.
const MAX_ITEMS_PER_MEASURE: usize = 128;
/// Upper bound on pitches per chord, so a hostile session cannot make a huge document.
const MAX_PITCHES_PER_CHORD: usize = 16;
/// Upper bound on notes collected per part, before `fill` builds onsets and spans, so a hostile
/// session cannot make `layout` accumulate an unbounded note vector.
const MAX_NOTES_PER_PART: usize = 100_000;
/// Note values a single notehead can show, in sixteenths (longest first).
const VALUES: [u32; 8] = [16, 12, 8, 6, 4, 3, 2, 1];

/// Score Setup (File › Score Setup…). Stored in the session's edit flags/values.
#[derive(Debug, Clone, PartialEq)]
pub struct ScoreSetup {
    pub title: String,
    pub composer: String,
    pub bars_per_system: u32,
    pub show_track_names: bool,
}

const TITLE_KEY: &str = "score.title=";
const COMPOSER_KEY: &str = "score.composer=";

impl ScoreSetup {
    pub fn from_session(s: &Session) -> Self {
        let text = |key: &str| s.edit.flags.iter().find_map(|f| f.strip_prefix(key)).map(str::to_string);
        let bars = s.edit.value("score.bars_per_system", 4.0);
        Self {
            title: text(TITLE_KEY).unwrap_or_else(|| s.name.clone()),
            composer: text(COMPOSER_KEY).unwrap_or_default(),
            bars_per_system: if bars.is_finite() { bars.clamp(1.0, 16.0) as u32 } else { 4 },
            show_track_names: !s.edit.flag("score.hide_names"),
        }
    }

    pub fn store(&self, s: &mut Session) {
        s.edit.flags.retain(|f| !f.starts_with(TITLE_KEY) && !f.starts_with(COMPOSER_KEY));
        let clean = |t: &str| t.chars().filter(|c| !c.is_control()).take(200).collect::<String>();
        s.edit.flags.insert(format!("{TITLE_KEY}{}", clean(&self.title)));
        s.edit.flags.insert(format!("{COMPOSER_KEY}{}", clean(&self.composer)));
        s.edit.values.insert("score.bars_per_system".into(), f64::from(self.bars_per_system.clamp(1, 16)));
        s.edit.set_flag("score.hide_names", !self.show_track_names);
    }
}

/// Physical paper for File › Print Score. Automatic keeps the original full-height SVG.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum ScorePaperSize {
    #[default]
    Automatic,
    A4,
    Letter,
}

impl ScorePaperSize {
    pub const fn id(self) -> &'static str {
        match self {
            Self::Automatic => "automatic",
            Self::A4 => "a4",
            Self::Letter => "letter",
        }
    }

    pub fn parse(id: &str) -> Option<Self> {
        match id {
            "automatic" => Some(Self::Automatic),
            "a4" => Some(Self::A4),
            "letter" => Some(Self::Letter),
            _ => None,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum ScoreOrientation {
    #[default]
    Portrait,
    Landscape,
}

impl ScoreOrientation {
    pub const fn id(self) -> &'static str {
        match self {
            Self::Portrait => "portrait",
            Self::Landscape => "landscape",
        }
    }

    pub fn parse(id: &str) -> Option<Self> {
        match id {
            "portrait" => Some(Self::Portrait),
            "landscape" => Some(Self::Landscape),
            _ => None,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct ScoreMargins {
    pub top: f64,
    pub bottom: f64,
    pub left: f64,
    pub right: f64,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum ScoreLengthUnit {
    #[default]
    Millimeters,
    Inches,
}

impl ScoreLengthUnit {
    pub const fn id(self) -> &'static str {
        match self {
            Self::Millimeters => "mm",
            Self::Inches => "in",
        }
    }

    pub fn parse(id: &str) -> Option<Self> {
        match id {
            "mm" => Some(Self::Millimeters),
            "in" => Some(Self::Inches),
            _ => None,
        }
    }

    pub const fn millimeters_per_unit(self) -> f64 {
        match self {
            Self::Millimeters => 1.0,
            Self::Inches => 25.4,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct ScorePaper {
    pub size: ScorePaperSize,
    pub orientation: ScoreOrientation,
    pub margins_mm: ScoreMargins,
    /// Distance between the outside staff lines. Zero scales the engraving to fit.
    pub staff_height_mm: f64,
    /// Space between the outside lines of adjacent staves or systems. Zero uses engraving defaults.
    pub staff_gap_mm: f64,
    pub system_gap_mm: f64,
    pub display_unit: ScoreLengthUnit,
}

impl ScorePaper {
    pub fn from_session(s: &Session) -> Self {
        let size = if s.edit.flag("score.paper.a4") {
            ScorePaperSize::A4
        } else if s.edit.flag("score.paper.letter") {
            ScorePaperSize::Letter
        } else {
            ScorePaperSize::Automatic
        };
        let orientation = if s.edit.flag("score.paper.landscape") { ScoreOrientation::Landscape } else { ScoreOrientation::Portrait };
        let measure = |key: &str| {
            let mm = s.edit.value(key, 0.0);
            if mm.is_finite() { mm.max(0.0) } else { 0.0 }
        };
        let margins_mm = ScoreMargins {
            top: measure("score.paper.top_mm"),
            bottom: measure("score.paper.bottom_mm"),
            left: measure("score.paper.left_mm"),
            right: measure("score.paper.right_mm"),
        };
        let staff_height_mm = measure("score.paper.staff_height_mm");
        let display_unit = if s.edit.flag("score.paper.inches") { ScoreLengthUnit::Inches } else { ScoreLengthUnit::Millimeters };
        Self {
            size,
            orientation,
            margins_mm,
            staff_height_mm,
            staff_gap_mm: measure("score.paper.staff_gap_mm"),
            system_gap_mm: measure("score.paper.system_gap_mm"),
            display_unit,
        }
    }

    pub fn store(self, s: &mut Session) {
        s.edit.set_flag("score.paper.a4", self.size == ScorePaperSize::A4);
        s.edit.set_flag("score.paper.letter", self.size == ScorePaperSize::Letter);
        s.edit.set_flag("score.paper.landscape", self.orientation == ScoreOrientation::Landscape);
        s.edit.set_flag("score.paper.inches", self.display_unit == ScoreLengthUnit::Inches);
        for (key, mm) in [
            ("score.paper.top_mm", self.margins_mm.top),
            ("score.paper.bottom_mm", self.margins_mm.bottom),
            ("score.paper.left_mm", self.margins_mm.left),
            ("score.paper.right_mm", self.margins_mm.right),
            ("score.paper.staff_height_mm", self.staff_height_mm),
            ("score.paper.staff_gap_mm", self.staff_gap_mm),
            ("score.paper.system_gap_mm", self.system_gap_mm),
        ] {
            if mm == 0.0 {
                s.edit.values.remove(key);
            } else {
                s.edit.values.insert(key.into(), mm);
            }
        }
    }

    fn dimensions_mm(self) -> Option<(f64, f64)> {
        let (width, height) = match self.size {
            ScorePaperSize::Automatic => return None,
            ScorePaperSize::A4 => (210.0, 297.0),
            ScorePaperSize::Letter => (215.9, 279.4),
        };
        Some(if self.orientation == ScoreOrientation::Landscape { (height, width) } else { (width, height) })
    }

    pub(crate) fn printable_area_mm(self) -> Result<Option<(f64, f64)>, &'static str> {
        let values = [
            self.staff_height_mm,
            self.staff_gap_mm,
            self.system_gap_mm,
            self.margins_mm.top,
            self.margins_mm.bottom,
            self.margins_mm.left,
            self.margins_mm.right,
        ];
        if !values.into_iter().all(|mm| mm.is_finite() && mm >= 0.0) {
            return Err("Print dimensions must be nonnegative millimeters");
        }
        let Some((width, height)) = self.dimensions_mm() else { return Ok(None) };
        let horizontal = width - self.margins_mm.left - self.margins_mm.right;
        let vertical = height - self.margins_mm.top - self.margins_mm.bottom;
        if horizontal <= 0.0 || vertical <= 0.0 {
            return Err("Print margins must leave space on the page");
        }
        Ok(Some((horizontal, vertical)))
    }
}

/// Visibility of score credits in the editor. The printed credits use the saved text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScoreEditorCredits {
    pub show_title: bool,
    pub show_composer: bool,
}

impl ScoreEditorCredits {
    pub fn from_session(session: &Session) -> Self {
        Self { show_title: !session.edit.flag("score.editor_hide_title"), show_composer: !session.edit.flag("score.editor_hide_composer") }
    }

    pub fn store(self, session: &mut Session) {
        session.edit.set_flag("score.editor_hide_title", !self.show_title);
        session.edit.set_flag("score.editor_hide_composer", !self.show_composer);
    }
}

/// Session setting for ending the Score Editor at the last written measure.
pub const EDITOR_FINAL_BAR: &str = "score.editor_final_bar";

/// How an individual part engraves notes that extend beyond the next distinct onset.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OverlapNotation {
    #[default]
    Tie,
    Truncate,
}

impl OverlapNotation {
    fn key(track: TrackId) -> String {
        format!("score.truncate_overlaps={}", track.0)
    }

    pub fn for_track(session: &Session, track: TrackId) -> Self {
        if session.edit.flag(&Self::key(track)) { Self::Truncate } else { Self::Tie }
    }

    pub fn store(self, session: &mut Session, track: TrackId) {
        session.edit.set_flag(&Self::key(track), self == Self::Truncate);
    }

    pub const fn id(self) -> &'static str {
        match self {
            Self::Tie => "tie",
            Self::Truncate => "truncate",
        }
    }

    pub fn parse(id: &str) -> Option<Self> {
        match id {
            "tie" => Some(Self::Tie),
            "truncate" => Some(Self::Truncate),
            _ => None,
        }
    }
}

fn grand_staff_split_key(track: TrackId) -> String {
    format!("score.grand_staff_split.{}", track.0)
}

/// The minimum written MIDI pitch assigned to treble. No override keeps the legacy layout.
pub fn grand_staff_split(session: &Session, track: TrackId) -> Option<u8> {
    let value = *session.edit.values.get(&grand_staff_split_key(track))?;
    ((0.0..=127.0).contains(&value) && value.fract() == 0.0).then_some(value as u8)
}

pub(crate) fn set_grand_staff_split(session: &mut Session, track: TrackId, split: Option<u8>) {
    let key = grand_staff_split_key(track);
    if let Some(split) = split {
        session.edit.values.insert(key, f64::from(split));
    } else {
        session.edit.values.remove(&key);
    }
}

/// Written clef for one part, independent of MIDI pitch.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum WrittenClef {
    #[default]
    Automatic,
    Treble,
    Bass,
}

impl WrittenClef {
    fn key(track: TrackId) -> String {
        format!("score.written_clef.{}", track.0)
    }

    pub fn for_track(session: &Session, track: TrackId) -> Self {
        match session.edit.value(&Self::key(track), 0.0) {
            1.0 => Self::Treble,
            -1.0 => Self::Bass,
            _ => Self::Automatic,
        }
    }

    pub fn store(self, session: &mut Session, track: TrackId) {
        let key = Self::key(track);
        match self {
            Self::Automatic => {
                session.edit.values.remove(&key);
            }
            Self::Treble => {
                session.edit.values.insert(key, 1.0);
            }
            Self::Bass => {
                session.edit.values.insert(key, -1.0);
            }
        }
    }

    pub const fn id(self) -> &'static str {
        match self {
            Self::Automatic => "automatic",
            Self::Treble => "treble",
            Self::Bass => "bass",
        }
    }

    pub fn parse(id: &str) -> Option<Self> {
        match id {
            "automatic" => Some(Self::Automatic),
            "treble" => Some(Self::Treble),
            "bass" => Some(Self::Bass),
            _ => None,
        }
    }

    fn bass_for_export(self, notes: &[(i64, i64, u8)]) -> bool {
        match self {
            Self::Automatic => !notes.is_empty() && notes.iter().map(|note| f64::from(note.2)).sum::<f64>() / (notes.len() as f64) < 57.0,
            Self::Treble => false,
            Self::Bass => true,
        }
    }
}

/// Written transposition for common transposing instruments, owned by the score.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum WrittenTransposition {
    #[default]
    Concert,
    BFlat,
    EFlat,
    F,
}

impl WrittenTransposition {
    fn key(track: TrackId) -> String {
        format!("score.written_transposition.{}", track.0)
    }

    pub fn for_track(session: &Session, track: TrackId) -> Self {
        match session.edit.value(&Self::key(track), 0.0) {
            2.0 => Self::BFlat,
            9.0 => Self::EFlat,
            7.0 => Self::F,
            _ => Self::Concert,
        }
    }

    pub fn store(self, session: &mut Session, track: TrackId) {
        let key = Self::key(track);
        if self == Self::Concert {
            session.edit.values.remove(&key);
        } else {
            session.edit.values.insert(key, f64::from(self.semitones()));
        }
    }

    pub const fn id(self) -> &'static str {
        match self {
            Self::Concert => "concert",
            Self::BFlat => "bb",
            Self::EFlat => "eb",
            Self::F => "f",
        }
    }

    pub fn parse(id: &str) -> Option<Self> {
        match id {
            "concert" => Some(Self::Concert),
            "bb" => Some(Self::BFlat),
            "eb" => Some(Self::EFlat),
            "f" => Some(Self::F),
            _ => None,
        }
    }

    const fn semitones(self) -> u8 {
        match self {
            Self::Concert => 0,
            Self::BFlat => 2,
            Self::EFlat => 9,
            Self::F => 7,
        }
    }

    const fn steps(self) -> usize {
        match self {
            Self::Concert => 0,
            Self::BFlat => 1,
            Self::EFlat => 5,
            Self::F => 4,
        }
    }

    pub fn written_pitch(self, sounding: u8) -> u8 {
        sounding.saturating_add(self.semitones())
    }

    pub fn sounding_pitch(self, written: u8) -> Option<u8> {
        written.checked_sub(self.semitones()).filter(|pitch| *pitch <= 127)
    }

    pub fn written_key(self, concert: ScoreKey) -> ScoreKey {
        let mut key = concert;
        for (letter, natural) in NATURAL_PITCHES.into_iter().enumerate() {
            let next = letter + self.steps();
            let destination = NATURAL_PITCHES[next % 7] + if next >= 7 { 12 } else { 0 };
            key.alterations[next % 7] = natural + concert.alterations[letter] + i16::from(self.semitones()) - destination;
        }
        key
    }
}

pub const NATURAL_PITCHES: [i16; 7] = [0, 2, 4, 5, 7, 9, 11];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ScoreKey {
    pub alterations: [i16; 7],
    pub minor: bool,
}

impl ScoreKey {
    pub fn parse(key: &str) -> Option<Self> {
        let (tonic, mode) = key.trim().split_once(char::is_whitespace)?;
        let mut name = tonic.chars();
        let first = name.next()?.to_ascii_uppercase();
        let letter = "CDEFGAB".chars().position(|c| c == first)?;
        let alteration = match name.as_str() {
            "" => 0,
            "#" | "♯" => 1,
            "b" | "♭" => -1,
            _ => return None,
        };
        let minor = match mode.trim().to_ascii_lowercase().as_str() {
            "major" | "maj" => false,
            "minor" | "min" => true,
            _ => return None,
        };
        let intervals = if minor { [0, 2, 3, 5, 7, 8, 10] } else { [0, 2, 4, 5, 7, 9, 11] };
        let mut alterations = [0; 7];
        for (degree, interval) in intervals.into_iter().enumerate() {
            let pitch = NATURAL_PITCHES[letter] + alteration + interval;
            let degree_letter = (letter + degree) % 7;
            let natural = NATURAL_PITCHES[degree_letter] + if letter + degree >= 7 { 12 } else { 0 };
            alterations[degree_letter] = pitch - natural;
        }
        Some(Self { alterations, minor })
    }
}

/// A per-part written rhythm grid. Source preserves the editor's original timing display.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum WrittenRhythmGrid {
    #[default]
    Source,
    Sixteenth,
    Eighth,
    Quarter,
    Half,
}

impl WrittenRhythmGrid {
    pub const ALL: [Self; 5] = [Self::Source, Self::Sixteenth, Self::Eighth, Self::Quarter, Self::Half];

    fn key(track: TrackId) -> String {
        format!("score.written_grid.{}", track.0)
    }

    const DEFAULT_KEY: &str = "score.default_written_grid";

    pub fn session_default(session: &Session) -> Self {
        session.edit.values.get(Self::DEFAULT_KEY).copied().and_then(Self::from_stored_value).unwrap_or_default()
    }

    pub fn store_session_default(self, session: &mut Session) {
        if self == Self::Source {
            session.edit.values.remove(Self::DEFAULT_KEY);
        } else {
            session.edit.values.insert(Self::DEFAULT_KEY.into(), self.stored_value());
        }
    }

    pub fn for_track(session: &Session, track: TrackId) -> Self {
        Self::track_override(session, track).unwrap_or_else(|| Self::session_default(session))
    }

    pub fn track_override(session: &Session, track: TrackId) -> Option<Self> {
        session.edit.values.get(&Self::key(track)).copied().and_then(Self::from_stored_value)
    }

    pub fn store_track_override(session: &mut Session, track: TrackId, grid: Option<Self>) {
        let key = Self::key(track);
        if let Some(grid) = grid {
            session.edit.values.insert(key, grid.stored_value());
        } else {
            session.edit.values.remove(&key);
        }
    }

    fn from_stored_value(value: f64) -> Option<Self> {
        Self::ALL.into_iter().find(|grid| grid.stored_value() == value)
    }

    fn stored_value(self) -> f64 {
        self.ticks().unwrap_or(0) as f64
    }

    pub const fn id(self) -> &'static str {
        match self {
            Self::Source => "source",
            Self::Sixteenth => "1/16",
            Self::Eighth => "1/8",
            Self::Quarter => "1/4",
            Self::Half => "1/2",
        }
    }

    pub fn parse(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|grid| grid.id() == id)
    }

    pub fn value(self) -> Option<NoteValue> {
        match self {
            Self::Source => None,
            Self::Sixteenth => Some(NoteValue::Sixteenth),
            Self::Eighth => Some(NoteValue::Eighth),
            Self::Quarter => Some(NoteValue::Quarter),
            Self::Half => Some(NoteValue::Half),
        }
    }

    fn ticks(self) -> Option<i64> {
        self.value().map(NoteValue::ticks)
    }

    /// Quantize both boundaries in absolute musical ticks while returning a display-only note at
    /// the original index. A collapsed note gets one grid interval where the clip has room.
    pub fn display_note(self, map: &TempoMap, base: i64, length: i64, mut note: soundcraft_midi::Note) -> soundcraft_midi::Note {
        let Some(step) = self.ticks() else { return note };
        if !(0..length).contains(&note.start) || note.length <= 0 {
            return note;
        }
        let clip_end = base.saturating_add(length);
        let onset = base.saturating_add(note.start);
        let release = base.saturating_add(note.end().min(length));
        let (lo, hi) = notation_grid_lines(map, onset, step);
        let start = if hi < clip_end { nearest_grid_line(onset, lo, hi) } else { lo }.max(base);
        let (lo, hi) = notation_grid_lines(map, release, step);
        let minimum_end = notation_grid_lines(map, start, step).1;
        let end = nearest_grid_line(release, lo, hi).max(minimum_end).min(clip_end);
        note.start = start.saturating_sub(base);
        note.length = end.saturating_sub(start).max(1);
        note
    }
}

// Subdivisions restart on each bar, including an abbreviated measure or a meter change.
fn notation_grid_lines(map: &TempoMap, tick: i64, step: i64) -> (i64, i64) {
    let bar = map.bar_beat_at_tick(tick).bar;
    let base = map.bar_start_tick(bar);
    let end = map.bar_start_tick(bar.saturating_add(1));
    let lo = base.saturating_add(tick.saturating_sub(base).div_euclid(step).saturating_mul(step));
    (lo, lo.saturating_add(step).min(end).max(lo.saturating_add(1)))
}

fn nearest_grid_line(tick: i64, lo: i64, hi: i64) -> i64 {
    if tick.saturating_sub(lo) <= hi.saturating_sub(tick) { lo } else { hi }
}

/// Cap each written note at the next distinct onset. Simultaneous notes keep their chord.
pub fn truncate_overlaps<T>(notes: &mut [(i64, i64, T)]) {
    notes.sort_by_key(|note| note.0);
    let mut onset = i64::MAX;
    let mut next = i64::MAX;
    for (start, end, _) in notes.iter_mut().rev() {
        if *start != onset {
            next = onset;
            onset = *start;
        }
        *end = (*end).min(next);
    }
}

fn score_tracks<'a>(s: &'a Session, tracks: &'a [TrackId]) -> impl Iterator<Item = &'a soundcraft_model::Track> {
    s.tracks.iter().filter(|t| matches!(t.kind, TrackKind::Midi | TrackKind::Instrument) && (tracks.is_empty() || tracks.contains(&t.id)))
}

/// Lay out the MIDI (and instrument) tracks `tracks` (all of them when empty).
pub fn layout(s: &Session, tracks: &[TrackId]) -> Vec<Part> {
    let sr = s.sample_rate;
    let mut raw: Vec<_> = Vec::new();
    for t in score_tracks(s, tracks) {
        let written = WrittenTransposition::for_track(s, t.id);
        let grid = WrittenRhythmGrid::for_track(s, t.id);
        let mut notes = Vec::new();
        for c in t.clips() {
            let ClipContent::Midi { sequence } = &c.content else { continue };
            if c.muted {
                continue;
            }
            let base = s.tempo.samples_to_ticks(c.start, sr);
            let end = s.tempo.samples_to_ticks(c.start.saturating_add(c.length), sr);
            for n in &sequence.notes {
                if notes.len() >= MAX_NOTES_PER_PART {
                    break;
                }
                let st = base.saturating_add(n.start);
                if st < base || st >= end || n.length <= 0 {
                    continue;
                }
                let display = grid.display_note(&s.tempo, base, end.saturating_sub(base), *n);
                let a = quantize(base.saturating_add(display.start));
                let b = quantize(base.saturating_add(display.end()).min(end)).max(a + 1);
                notes.push((a, b, written.written_pitch(n.pitch)));
            }
        }
        raw.push((t, notes));
    }
    let last = raw.iter().flat_map(|(_, n)| n.iter().map(|x| x.1)).max().unwrap_or(0);
    let bars = measure_grid(s, last);
    raw.into_iter()
        .map(|(track, mut notes)| {
            if OverlapNotation::for_track(s, track.id) == OverlapNotation::Truncate {
                truncate_overlaps(&mut notes);
            }
            let bass = WrittenClef::for_track(s, track.id).bass_for_export(&notes);
            Part { name: track.name.clone(), bass, measures: fill(&bars, &notes) }
        })
        .collect()
}

fn quantize(tick: i64) -> i64 {
    (tick.max(0) + UNIT / 2) / UNIT
}

/// (start unit, length in units, numerator, denominator) per measure, covering `end_unit`.
fn measure_grid(s: &Session, end_unit: i64) -> Vec<(i64, i64, u32, u32)> {
    let mut v = Vec::new();
    let mut bar = 1;
    loop {
        let a = s.tempo.bar_start_tick(bar);
        let b = s.tempo.bar_start_tick(bar + 1);
        let m = s.tempo.meter_at_tick(a);
        if b <= a {
            break;
        }
        let (ua, ub) = (a / UNIT, b / UNIT);
        bar += 1;
        if ub <= ua {
            // A bar shorter than a sixteenth that does not reach the next unit: the following
            // bar carries this span, so the grid stays contiguous.
            continue;
        }
        // Bars shorter than a sixteenth are written as one measure of the units they cover, so
        // the time signature matches the measure's content.
        let (num, den) = if m.ticks_per_bar() < UNIT { (u32::try_from(ub - ua).unwrap_or(1), 16) } else { (m.numerator, m.denominator) };
        v.push((ua, ub - ua, num, den));
        if ub >= end_unit.max(1) || v.len() >= MAX_MEASURES {
            break;
        }
    }
    v
}

/// Split `units` into note values that a single notehead can show.
fn split_units(mut units: i64) -> Vec<u32> {
    let mut out = Vec::new();
    while units > 0 {
        let v = VALUES.iter().copied().find(|v| i64::from(*v) <= units).unwrap_or(1);
        out.push(v);
        units -= i64::from(v);
    }
    out
}

/// Chord pitch activity between adjacent note onsets and ends, with pitch-specific ties.
type PitchedSpan = (i64, i64, Vec<u8>, Vec<u8>, Vec<u8>);

fn pitch_spans(notes: &[(i64, i64, u8)], limit: i64) -> Vec<PitchedSpan> {
    #[derive(Default)]
    struct Events {
        starts: Vec<(usize, u8)>,
        ends: Vec<(usize, u8)>,
    }
    let mut events: std::collections::BTreeMap<i64, Events> = std::collections::BTreeMap::new();
    for (id, &(a, b, pitch)) in notes.iter().enumerate() {
        if a >= b || a >= limit || b <= 0 || pitch > 127 {
            continue;
        }
        events.entry(a.max(0)).or_default().starts.push((id, pitch));
        events.entry(b.min(limit)).or_default().ends.push((id, pitch));
    }
    let events: Vec<_> = events.into_iter().collect();
    // Only admitted notes may end activity; rejected starts must not silence later notes.
    let mut admitted = std::collections::BTreeSet::new();
    let mut active = [0usize; 128];
    let mut spans = Vec::new();
    for pair in events.windows(2) {
        let [(from, ev), (to, next)] = pair else { continue };
        for (id, pitch) in &ev.ends {
            if !admitted.remove(id) {
                continue;
            }
            if let Some(count) = active.get_mut(usize::from(*pitch)) {
                *count = count.saturating_sub(1);
            }
        }
        let tied_in: Vec<u8> = active
            .iter()
            .enumerate()
            .filter(|(p, n)| **n > 0 && !ev.starts.iter().any(|(_, pitch)| *pitch == *p as u8))
            .map(|(p, _)| p as u8)
            .collect();
        for (id, pitch) in &ev.starts {
            let idx = usize::from(*pitch);
            if active[idx] == 0 && active.iter().filter(|n| **n > 0).count() >= MAX_PITCHES_PER_CHORD {
                continue;
            }
            admitted.insert(*id);
            active[idx] = active[idx].saturating_add(1);
        }
        let pitches: Vec<u8> = active.iter().enumerate().filter(|(_, n)| **n > 0).map(|(p, _)| p as u8).collect();
        let mut ending = [0usize; 128];
        for (id, pitch) in &next.ends {
            if !admitted.contains(id) {
                continue;
            }
            if let Some(count) = ending.get_mut(usize::from(*pitch)) {
                *count = count.saturating_add(1);
            }
        }
        let tied_out: Vec<u8> = pitches
            .iter()
            .copied()
            .filter(|p| {
                active.get(usize::from(*p)).zip(ending.get(usize::from(*p))).is_some_and(|(a, b)| a > b)
                    && !next.starts.iter().any(|(_, pitch)| pitch == p)
            })
            .collect();
        if !pitches.is_empty() {
            spans.push((*from, *to, pitches, tied_in, tied_out));
        }
    }
    spans
}

/// A continuation of a sounding MIDI pitch across an engraving boundary on the staff.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct StaffTie {
    pub pitch: u8,
    pub from: i64,
    pub to: i64,
    pub continuation_length: i64,
}

/// The same pitch spans used for print and MusicXML, evaluated at exact editor ticks.
/// `bar_starts` are sorted, clip-relative boundaries; `notes` already reflect the part's overlap mode.
pub fn staff_ties(notes: &[soundcraft_midi::Note], length: i64, bar_starts: &[i64]) -> Vec<StaffTie> {
    let notes: Vec<_> = notes.iter().take(MAX_NOTES_PER_PART).map(|note| (note.start, note.end(), note.pitch)).collect();
    let spans = pitch_spans(&notes, length);
    let next_bar = |at| bar_starts.get(bar_starts.partition_point(|&bar| bar <= at)).copied().unwrap_or(i64::MAX);
    let mut ties = Vec::new();
    for (index, (start, end, pitches, _, tied_out)) in spans.iter().enumerate() {
        let mut from = *start;
        let mut boundary = next_bar(from);
        while boundary < *end {
            let continuation_end = next_bar(boundary).min(*end);
            ties.extend(pitches.iter().map(|&pitch| StaffTie { pitch, from, to: boundary, continuation_length: continuation_end - boundary }));
            from = boundary;
            boundary = continuation_end;
        }
        if let Some((next_start, next_end, ..)) = spans.get(index + 1)
            && next_start == end
        {
            let continuation_end = next_bar(*end).min(*next_end);
            ties.extend(tied_out.iter().map(|&pitch| StaffTie { pitch, from, to: *end, continuation_length: continuation_end - end }));
        }
    }
    ties
}

fn fill(bars: &[(i64, i64, u32, u32)], notes: &[(i64, i64, u8)]) -> Vec<Measure> {
    let limit = bars.last().map_or(0, |(start, length, _, _)| start.saturating_add(*length));
    let spans = pitch_spans(notes, limit);
    let mut measures = Vec::new();
    for (ms, ml, num, den) in bars {
        let me = ms + ml;
        let mut items = Vec::new();
        let mut cursor = *ms;
        let emit = |from: i64, to: i64, pitches: &[u8], tied_in: &[u8], tied_out: &[u8], items: &mut Vec<Item>| {
            let parts = split_units(to - from);
            let n = parts.len();
            for (k, u) in parts.into_iter().enumerate() {
                items.push(Item {
                    pitches: pitches.to_vec(),
                    units: u,
                    tie_stop: pitches.iter().copied().filter(|p| k > 0 || tied_in.contains(p)).collect(),
                    tie_start: pitches.iter().copied().filter(|p| k + 1 < n || tied_out.contains(p)).collect(),
                });
            }
        };
        for (a, b, ps, tied_in, tied_out) in spans.iter().filter(|(a, b, ..)| *b > *ms && *a < me) {
            let from = (*a).max(*ms).max(cursor);
            let to = (*b).min(me);
            if to <= from {
                continue;
            }
            if from > cursor {
                emit(cursor, from, &[], &[], &[], &mut items);
            }
            emit(from, to, ps, if from > *a { ps } else { tied_in }, if to < *b { ps } else { tied_out }, &mut items);
            cursor = to;
            if items.len() > MAX_ITEMS_PER_MEASURE {
                break;
            }
        }
        if cursor < me && items.len() <= MAX_ITEMS_PER_MEASURE {
            emit(cursor, me, &[], &[], &[], &mut items);
        }
        if items.len() > MAX_ITEMS_PER_MEASURE {
            let bar_len = me.saturating_sub(*ms);
            let mut keep = MAX_ITEMS_PER_MEASURE;
            loop {
                let kept: i64 = items.iter().take(keep).map(|i| i64::from(i.units)).sum();
                let rests = split_units(bar_len.saturating_sub(kept));
                if keep.saturating_add(rests.len()) <= MAX_ITEMS_PER_MEASURE || keep == 0 {
                    items.truncate(keep);
                    items.extend(rests.into_iter().map(|units| Item { pitches: Vec::new(), units, tie_start: Vec::new(), tie_stop: Vec::new() }));
                    break;
                }
                keep -= 1;
            }
            items.truncate(MAX_ITEMS_PER_MEASURE);
        }
        measures.push(Measure { numerator: *num, denominator: *den, items });
    }
    measures
}

/// (step, alter, octave) spelled with sharps.
fn shared_setup(setup: &ScoreSetup) -> craft_score::ScoreSetup {
    craft_score::ScoreSetup {
        software: "SoundCraft".into(),
        title: setup.title.clone(),
        composer: setup.composer.clone(),
        bars_per_system: setup.bars_per_system,
        show_track_names: setup.show_track_names,
    }
}

/// MusicXML 4.0 (partwise), written by the shared score serializer.
pub fn musicxml(parts: &[Part], setup: &ScoreSetup) -> Result<String, String> {
    craft_score::musicxml(parts, &shared_setup(setup))
}

/// Keep written pitches in MusicXML and tell readers how to play each transposing part.
pub fn session_musicxml(s: &Session, tracks: &[TrackId], parts: &[Part], setup: &ScoreSetup) -> Result<String, String> {
    let xml = musicxml(parts, setup)?;
    let transpositions: Vec<_> = score_tracks(s, tracks).map(|track| WrittenTransposition::for_track(s, track.id)).collect();
    if transpositions.iter().all(|value| *value == WrittenTransposition::Concert) {
        return Ok(xml);
    }
    let keys = concert_keys_for_measures(s, parts.iter().map(|part| part.measures.len()).max().unwrap_or(0));
    let mut output = String::with_capacity(xml.len());
    let mut chunks = xml.split_inclusive("  </part>\n");
    for transposition in transpositions {
        let part = chunks.next().ok_or("Score MusicXML is missing a part")?;
        if transposition == WrittenTransposition::Concert {
            output.push_str(part);
        } else {
            write_transposed_part(&mut output, part, &keys, transposition)?;
        }
    }
    for chunk in chunks {
        output.push_str(chunk);
    }
    if output.len() > MAX_OUTPUT_BYTES {
        return Err("Score MusicXML exceeds the export size limit".into());
    }
    Ok(output)
}

fn concert_keys_for_measures(s: &Session, count: usize) -> Vec<ScoreKey> {
    let mut events: Vec<_> = s.key_signatures.iter().collect();
    events.sort_by_key(|(sample, _)| *sample);
    let mut events = events.into_iter().peekable();
    let mut key = ScoreKey::default();
    measure_grid(s, i64::MAX)
        .into_iter()
        .take(count)
        .map(|(start, _, _, _)| {
            let at = s.tempo.tick_to_samples(start.saturating_mul(UNIT), s.sample_rate);
            while events.peek().is_some_and(|(sample, _)| *sample <= at) {
                if let Some((_, name)) = events.next() {
                    key = ScoreKey::parse(name).unwrap_or_default();
                }
            }
            key
        })
        .collect()
}

fn write_transposed_part(output: &mut String, part: &str, keys: &[ScoreKey], transposition: WrittenTransposition) -> Result<(), String> {
    let mut lines = part.split_inclusive('\n').peekable();
    let mut previous = None;
    let mut index = 0;
    while let Some(line) = lines.next() {
        output.push_str(line);
        if !line.starts_with("    <measure ") {
            continue;
        }
        let key = transposition.written_key(keys.get(index).copied().unwrap_or_default());
        let first = index == 0;
        index += 1;
        if previous == Some(key) {
            continue;
        }
        previous = Some(key);
        let attributes = if lines.peek().is_some_and(|line| line.starts_with("      <attributes>")) { lines.next() } else { None };
        write_transposed_attributes(output, attributes, key, first.then_some(transposition))?;
    }
    Ok(())
}

fn write_transposed_attributes(
    output: &mut String,
    attributes: Option<&str>,
    key: ScoreKey,
    opening: Option<WrittenTransposition>,
) -> Result<(), String> {
    use std::fmt::Write;
    let fifths = key.alterations.iter().sum::<i16>();
    let mode = if key.minor { "minor" } else { "major" };
    let key = format!("<key><fifths>{fifths}</fifths><mode>{mode}</mode></key>");
    output.push_str("      <attributes>");
    if let Some(attributes) = attributes {
        let inner = attributes
            .trim()
            .strip_prefix("<attributes>")
            .and_then(|line| line.strip_suffix("</attributes>"))
            .ok_or("Score MusicXML has invalid attributes")?;
        if let Some((before, after)) = inner.split_once("<key><fifths>0</fifths></key>") {
            output.push_str(before);
            output.push_str(&key);
            output.push_str(after);
        } else {
            output.push_str(&key);
            output.push_str(inner);
        }
    } else {
        output.push_str(&key);
    }
    if let Some(transposition) = opening {
        let diatonic = -(transposition.steps() as i16);
        let chromatic = -i16::from(transposition.semitones());
        let _ = write!(output, "<transpose><diatonic>{diatonic}</diatonic><chromatic>{chromatic}</chromatic></transpose>");
    }
    output.push_str("</attributes>\n");
    Ok(())
}

/// A printable SVG page, written by the shared score serializer.
pub fn svg(parts: &[Part], setup: &ScoreSetup) -> Result<String, String> {
    craft_score::svg(parts, &shared_setup(setup))
}

/// Fit the shared engraving to one sheet at the requested physical size. The original viewBox
/// preserves the notation positions and SVG's aspect-ratio fit keeps the entire score on the sheet.
pub fn print_svg(parts: &[Part], setup: &ScoreSetup, paper: ScorePaper) -> Result<String, String> {
    let mut output = svg(parts, setup)?;
    let Some((width, height)) = paper.dimensions_mm() else { return Ok(output) };
    let header = output.lines().next().ok_or("score SVG is missing its header")?;
    let start = header.find(" width=").ok_or("score SVG is missing its width")?;
    let end = header.find(" viewBox=").filter(|&end| end > start).ok_or("score SVG is missing its viewBox")?;
    let spacing = PrintSpacing::new(parts, setup, paper);
    if paper.margins_mm == ScoreMargins::default() && paper.staff_height_mm == 0.0 && !spacing.custom() {
        output.replace_range(start..end, &format!(" width=\"{width}mm\" height=\"{height}mm\" preserveAspectRatio=\"xMidYMid meet\""));
        return Ok(output);
    }

    let (native_width, native_height) = native_svg_size(header)?;
    let (horizontal, vertical) = paper.printable_area_mm()?.ok_or("Select a physical page size")?;
    let (scalable_height, fixed_height_mm) = spacing.heights(native_height);
    let fit = (horizontal / native_width).min((vertical - fixed_height_mm) / scalable_height);
    let scale = if paper.staff_height_mm > 0.0 { paper.staff_height_mm / PRINT_STAFF_HEIGHT } else { fit };
    if fit <= 0.0 || scale > fit + 1e-9 {
        return Err(
            "The score does not fit this sheet at the requested staff height. Reduce the staff height or margins, or choose larger paper.".into()
        );
    }
    let fitted_width = native_width * scale;
    let fitted_height = scalable_height * scale + fixed_height_mm;
    if spacing.custom() {
        output = spacing.reposition(&output, native_width, fitted_height / scale, scale)?;
    }
    let x = paper.margins_mm.left + (horizontal - fitted_width) * 0.5;
    let y = paper.margins_mm.top + (vertical - fitted_height) * 0.5;
    output.replace_range(start..end, &format!(" x=\"{x}\" y=\"{y}\" width=\"{fitted_width}\" height=\"{fitted_height}\" overflow=\"hidden\""));
    output.insert_str(
        0,
        &format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width}mm\" height=\"{height}mm\" viewBox=\"0 0 {width} {height}\">\n<rect width=\"100%\" height=\"100%\" fill=\"white\"/>\n"
        ),
    );
    output.push_str("</svg>\n");
    Ok(output)
}

// Vertical geometry of the shared SVG engraver, in viewBox units.
const PRINT_STAFF_HEIGHT: f64 = 28.0;
const PRINT_STAFF_ADVANCE: f64 = 70.0;
const PRINT_SYSTEM_GAP: f64 = 82.0;
const PRINT_TOP: f64 = 110.0;
const PRINT_MARGIN: f64 = 48.0;

struct PrintSpacing {
    staves: usize,
    systems: usize,
    staff_gap_mm: f64,
    system_gap_mm: f64,
    track_names: bool,
}

impl PrintSpacing {
    fn new(parts: &[Part], setup: &ScoreSetup, paper: ScorePaper) -> Self {
        let staves = parts.len();
        let measures = parts.iter().map(|part| part.measures.len()).max().unwrap_or(0);
        let systems = measures.div_ceil(setup.bars_per_system.clamp(1, 16) as usize).max(1);
        Self {
            staves,
            systems,
            staff_gap_mm: if staves > 1 { paper.staff_gap_mm } else { 0.0 },
            system_gap_mm: if staves > 0 && systems > 1 { paper.system_gap_mm } else { 0.0 },
            track_names: setup.show_track_names,
        }
    }

    fn custom(&self) -> bool {
        self.staff_gap_mm > 0.0 || self.system_gap_mm > 0.0
    }

    // Automatic staff height still has to leave room for gaps with fixed millimeter sizes.
    fn heights(&self, mut scalable: f64) -> (f64, f64) {
        let mut fixed = 0.0;
        if self.staff_gap_mm > 0.0 {
            let gaps = (self.systems * (self.staves - 1)) as f64;
            scalable -= gaps * (PRINT_STAFF_ADVANCE - PRINT_STAFF_HEIGHT);
            fixed += gaps * self.staff_gap_mm;
        }
        if self.system_gap_mm > 0.0 {
            let gaps = (self.systems - 1) as f64;
            scalable -= gaps * PRINT_SYSTEM_GAP;
            fixed += gaps * self.system_gap_mm;
        }
        (scalable, fixed)
    }

    fn system_advance(&self, staff_advance: f64, system_gap: f64) -> f64 {
        (self.staves - 1) as f64 * staff_advance + PRINT_STAFF_HEIGHT + system_gap
    }

    /// The shared SVG writes each staff and its complete notation consecutively. Locate the long
    /// horizontal rules at the expected staff origins, then move whole groups of existing artwork.
    fn boundaries(&self, output: &str, width: f64) -> Result<Vec<usize>, String> {
        let native_system = self.system_advance(PRINT_STAFF_ADVANCE, PRINT_SYSTEM_GAP);
        let name_column = if self.track_names { 70.0 } else { 0.0 };
        // The staff rules start 30 units before the music, inside its 34-unit clef column.
        let left = PRINT_MARGIN + name_column + 4.0;
        let right = width - PRINT_MARGIN;
        let rules = (0..self.systems).flat_map(|system| {
            (0..self.staves).map(move |staff| {
                let y = PRINT_TOP + system as f64 * native_system + staff as f64 * PRINT_STAFF_ADVANCE;
                format!("<line x1=\"{left:.1}\" y1=\"{y:.1}\" x2=\"{right:.1}\" y2=\"{y:.1}\"")
            })
        });
        let mut rules = rules.peekable();
        let mut boundaries = Vec::with_capacity(self.systems * self.staves + 1);
        let mut offset = 0;
        for line in output.split_inclusive('\n') {
            if rules.peek().is_some_and(|rule| line.starts_with(rule.as_str())) {
                let start = if self.track_names && boundaries.len() < self.staves {
                    let y = PRINT_TOP + boundaries.len() as f64 * PRINT_STAFF_ADVANCE + 18.0;
                    let label = format!("<text x=\"{PRINT_MARGIN}\" y=\"{y:.1}\" font-size=\"11\">");
                    output[..offset].rfind(&label).ok_or("The score SVG has no track label at the expected position")?
                } else {
                    offset
                };
                boundaries.push(start);
                rules.next();
            }
            offset += line.len();
        }
        if rules.peek().is_some() {
            return Err("The score SVG does not expose the expected staff positions".into());
        }
        boundaries.push(output.rfind("</svg>").ok_or("The score SVG has no closing tag")?);
        Ok(boundaries)
    }

    fn reposition(&self, output: &str, width: f64, height: f64, scale: f64) -> Result<String, String> {
        use std::fmt::Write;
        let boundaries = self.boundaries(output, width)?;
        let staff_advance = if self.staff_gap_mm > 0.0 { PRINT_STAFF_HEIGHT + self.staff_gap_mm / scale } else { PRINT_STAFF_ADVANCE };
        let system_gap = if self.system_gap_mm > 0.0 { self.system_gap_mm / scale } else { PRINT_SYSTEM_GAP };
        let system_advance = self.system_advance(staff_advance, system_gap);
        let native_system = self.system_advance(PRINT_STAFF_ADVANCE, PRINT_SYSTEM_GAP);
        let mut spaced = String::with_capacity(output.len());
        let (prefix, viewbox) = output[..boundaries[0]].split_once(" viewBox=\"").ok_or("score SVG is missing its viewBox")?;
        let (_, suffix) = viewbox.split_once('"').ok_or("score SVG has an invalid viewBox")?;
        let _ = write!(spaced, "{prefix} viewBox=\"0 0 {width} {height}\"{suffix}");
        for (index, bounds) in boundaries.windows(2).enumerate() {
            let (system, staff) = (index / self.staves, index % self.staves);
            let delta = system as f64 * (system_advance - native_system) + staff as f64 * (staff_advance - PRINT_STAFF_ADVANCE);
            let _ = writeln!(spaced, "<g transform=\"translate(0 {delta})\">");
            spaced.push_str(&output[bounds[0]..bounds[1]]);
            spaced.push_str("</g>\n");
        }
        spaced.push_str(&output[*boundaries.last().ok_or("The score SVG has no staff boundaries")?..]);
        if spaced.len() > MAX_OUTPUT_BYTES {
            return Err("Score SVG exceeds the export size limit".into());
        }
        Ok(spaced)
    }
}

/// Read the intrinsic engraving bounds from the renderer's root viewBox.
fn native_svg_size(header: &str) -> Result<(f64, f64), &'static str> {
    let bounds = header.split_once(" viewBox=\"").and_then(|(_, tail)| tail.split_once('"')).ok_or("score SVG is missing its viewBox")?.0;
    let mut values = bounds.split_ascii_whitespace().skip(2);
    let dimension = |text: Option<&str>| {
        text.and_then(|value| value.parse::<f64>().ok()).filter(|&value| value.is_finite() && value > 0.0).ok_or("score SVG has invalid bounds")
    };
    Ok((dimension(values.next())?, dimension(values.next())?))
}

#[cfg(test)]
fn musicxml_budgeted(parts: &[Part], setup: &ScoreSetup, budget: usize) -> Result<String, String> {
    craft_score::musicxml_budgeted(parts, &shared_setup(setup), budget)
}

#[cfg(test)]
fn svg_budgeted(parts: &[Part], setup: &ScoreSetup, budget: usize) -> Result<String, String> {
    craft_score::svg_budgeted(parts, &shared_setup(setup), budget)
}

#[cfg(test)]
mod tests {
    use super::*;

    proptest::proptest! {
        #[test]
        fn score_preserves_pitch_activity(notes in proptest::collection::vec((0i64..32, 1i64..32, 48u8..64), 0..20)) {
            let notes: Vec<_> = notes.into_iter().map(|(a, length, pitch)| (a, a + length, pitch)).collect();
            let measures = fill(&[(0, 16, 4, 4), (16, 16, 4, 4), (32, 16, 4, 4), (48, 16, 4, 4)], &notes);
            let mut at = 0i64;
            for m in measures {
                proptest::prop_assert_eq!(m.items.iter().map(|i| i.units).sum::<u32>(), 16);
                for item in m.items {
                    for tick in at..at + i64::from(item.units) {
                        let expected: Vec<u8> = (48..64).filter(|pitch| notes.iter().any(|(a, b, p)| p == pitch && *a <= tick && tick < *b)).collect();
                        proptest::prop_assert_eq!(&item.pitches, &expected);
                    }
                    let end = at + i64::from(item.units);
                    let tied_in: Vec<_> = item.pitches.iter().copied().filter(|p| {
                        notes.iter().any(|(a, b, pitch)| pitch == p && *a < at && at < *b)
                            && !notes.iter().any(|(a, _, pitch)| pitch == p && *a == at)
                    }).collect();
                    let tied_out: Vec<_> = item.pitches.iter().copied().filter(|p| {
                        end < 64 && notes.iter().any(|(a, b, pitch)| pitch == p && *a < end && end < *b)
                            && !notes.iter().any(|(a, _, pitch)| pitch == p && *a == end)
                    }).collect();
                    proptest::prop_assert_eq!(item.tie_stop, tied_in);
                    proptest::prop_assert_eq!(item.tie_start, tied_out);
                    at = end;
                }
            }
            proptest::prop_assert_eq!(at, 64);
        }
    }

    #[test]
    fn rejected_note_end_does_not_silence_later_admitted_pitch() {
        let mut notes: Vec<_> = (48..64).map(|pitch| (0, 30, pitch)).collect();
        notes.extend([(10, 50, 64), (30, 80, 64)]);
        let measures = fill(&[(0, 80, 20, 4)], &notes);
        let mut at = 0;
        for item in &measures[0].items {
            let end = at + i64::from(item.units);
            for tick in at..end {
                assert_eq!(item.pitches.contains(&64), (30..80).contains(&tick));
            }
            if item.pitches.contains(&64) {
                assert_eq!(item.tie_stop.contains(&64), at > 30);
                assert_eq!(item.tie_start.contains(&64), end < 80);
            }
            at = end;
        }
        assert_eq!(at, 80);
    }

    #[test]
    fn staff_ties_use_exact_onsets_and_split_across_the_barline() {
        use soundcraft_midi::Note;
        let note = |pitch, start, length| Note { pitch, start, length, velocity: 90, release_velocity: 64, muted: false, channel: 0 };
        let notes = [note(60, 100, 1500), note(64, 733, 867)];
        assert_eq!(
            staff_ties(&notes, 1920, &[0, 960]),
            [
                StaffTie { pitch: 60, from: 100, to: 733, continuation_length: 227 },
                StaffTie { pitch: 60, from: 733, to: 960, continuation_length: 640 },
                StaffTie { pitch: 64, from: 733, to: 960, continuation_length: 640 }
            ]
        );
    }

    #[test]
    fn score_overlap_mode_changes_the_written_boundary_and_ties_only_on_its_part() {
        use soundcraft_midi::{Note, Sequence};
        use soundcraft_model::{ChannelFormat, Clip};
        const Q: i64 = TICKS_PER_QUARTER;
        let mut session = Session::default();
        let keys = session.add_track(TrackKind::Midi, ChannelFormat::Mono, Some("Keys"));
        let pad = session.add_track(TrackKind::Midi, ChannelFormat::Mono, Some("Pad"));
        let make_note = |pitch, start, length| Note { pitch, start, length, velocity: 90, release_velocity: 64, muted: false, channel: 0 };
        let notes = vec![make_note(61, 0, 2 * Q), make_note(64, 0, 2 * Q), make_note(69, Q, Q)];
        let length = session.tempo.tick_to_samples(4 * Q, session.sample_rate);
        for track in [keys, pad] {
            let id = session.new_clip_id();
            let sequence = Sequence { notes: notes.clone(), ..Sequence::default() };
            crate::edit::place_clip(&mut session, track, Clip::midi(id, "Phrase", 0, length, sequence));
        }
        let mut engine = crate::Engine::new(session);
        let before = layout(engine.session(), &[keys]);
        assert_eq!(before[0].measures[0].items[0].tie_start, [61, 64]);
        assert_eq!(before[0].measures[0].items[1].pitches, [61, 64, 69]);

        engine.execute("file.score_overlap", &serde_json::json!({"track": keys.0, "mode": "truncate"})).unwrap();
        let snapshot = engine.session().to_json().unwrap();
        let reopened = Session::from_json(&snapshot).unwrap();
        let after = layout(&reopened, &[keys]);
        let other = layout(&reopened, &[pad]);
        let early = &after[0].measures[0].items[0];
        let next = &after[0].measures[0].items[1];
        assert_eq!((early.units, early.pitches.as_slice()), (4, &[61, 64][..]));
        assert_eq!((next.units, next.pitches.as_slice()), (4, &[69][..]));
        assert!(after[0].measures[0].items.iter().all(|item| item.tie_start.is_empty() && item.tie_stop.is_empty()));
        assert_eq!(other[0].measures[0].items[0].tie_start, [61, 64]);
        let lengths = |parts: &[Part]| {
            parts[0].measures.iter().map(|m| (m.numerator, m.denominator, m.items.iter().map(|item| item.units).sum::<u32>())).collect::<Vec<_>>()
        };
        assert_eq!(lengths(&before), lengths(&after));

        let setup = ScoreSetup::from_session(&reopened);
        let both = [musicxml(&before, &setup).unwrap(), musicxml(&after, &setup).unwrap()];
        assert!(both[0].contains("<tie type=\"start\""));
        assert!(!both[1].contains("<tie type=\"start\""));
        assert!(both.iter().all(|xml| xml.contains("<alter>1</alter>")));
        assert_ne!(svg(&before, &setup).unwrap(), svg(&after, &setup).unwrap());
        let ClipContent::Midi { sequence } = &reopened.track(keys).unwrap().clips()[0].content else { panic!("expected a MIDI clip") };
        assert_eq!(sequence.notes, notes);
        assert!(engine.undo());
        assert_eq!(OverlapNotation::for_track(engine.session(), keys), OverlapNotation::Tie);
    }

    #[test]
    fn unequal_chord_durations_are_preserved_in_layout_and_exports() {
        let measures = fill(&[(0, 16, 4, 4)], &[(0, 4, 60), (0, 16, 64)]);
        let items = &measures[0].items;
        assert_eq!(items.iter().map(|i| i.units).sum::<u32>(), 16);
        assert_eq!(items.iter().filter(|i| i.pitches.contains(&60)).map(|i| i.units).sum::<u32>(), 4);
        assert_eq!(items.iter().filter(|i| i.pitches.contains(&64)).map(|i| i.units).sum::<u32>(), 16);
        assert_eq!(items[0].tie_start, vec![64]);
        assert_eq!(items[1].tie_stop, vec![64]);
        let parts = vec![Part { name: "Keys".into(), bass: false, measures }];
        let setup = ScoreSetup::from_session(&Session::default());
        let xml = musicxml(&parts, &setup).unwrap();
        let notes: Vec<_> = xml.split("<note>").skip(1).map(|n| n.split("</note>").next().unwrap()).collect();
        assert!(notes[0].contains("<step>C</step>") && notes[0].contains("<duration>4</duration>"));
        assert!(!notes[0].contains("<tie "));
        assert!(notes[1].contains("<tie type=\"start\"/>") && notes[1].contains("<chord/>"));
        assert!(notes[2].contains("<duration>12</duration>") && notes[2].contains("<tie type=\"stop\"/>"));
        assert_eq!(svg(&parts, &setup).unwrap().matches("stroke-width=\"0.9\"").count(), 1);
    }

    #[test]
    fn overlapping_notes_continue_and_repeated_notes_are_not_tied() {
        let m = fill(&[(0, 16, 4, 4), (16, 16, 4, 4)], &[(0, 20, 60), (4, 8, 64), (20, 24, 60)]);
        let items: Vec<_> = m.iter().flat_map(|m| &m.items).collect();
        assert_eq!(items.iter().filter(|i| i.pitches.contains(&60)).map(|i| i.units).sum::<u32>(), 24);
        assert_eq!(items.iter().filter(|i| i.pitches.contains(&64)).map(|i| i.units).sum::<u32>(), 4);
        assert_eq!(m[1].items[0].tie_stop, vec![60]);
        assert!(m[1].items[0].tie_start.is_empty());
        assert!(m[1].items[1].tie_stop.is_empty());
    }

    #[test]
    fn split_units_uses_representable_values() {
        assert_eq!(split_units(16), vec![16]);
        assert_eq!(split_units(5), vec![4, 1]);
        assert_eq!(split_units(7), vec![6, 1]);
        assert!(split_units(0).is_empty());
    }

    #[test]
    fn measures_fill_exactly_and_tie_across_bars() {
        // 4/4: one bar = 16 units. A note from unit 12 to 20 crosses the bar line.
        let bars = vec![(0, 16, 4, 4), (16, 16, 4, 4)];
        let m = fill(&bars, &[(0, 4, 60), (0, 4, 64), (12, 20, 67)]);
        assert_eq!(m.len(), 2);
        for meas in &m {
            assert_eq!(meas.items.iter().map(|i| i.units).sum::<u32>(), 16);
        }
        assert_eq!(m[0].items[0].pitches, vec![60, 64]);
        assert!(m[0].items.last().is_some_and(|i| !i.tie_start.is_empty()));
        assert_eq!(m[1].items[0].tie_stop, vec![67]);
    }

    #[test]
    fn demo_exports_well_formed_documents() {
        let e = crate::demo::demo_engine();
        let parts = layout(e.session(), &[]);
        assert!(!parts.is_empty(), "demo has MIDI tracks");
        let setup = ScoreSetup::from_session(e.session());
        let x = musicxml(&parts, &setup).expect("demo musicxml fits");
        assert!(x.contains("<score-partwise") && x.contains("<pitch>") && x.trim_end().ends_with("</score-partwise>"));
        assert_eq!(x.matches("<measure ").count(), x.matches("</measure>").count());
        let s = svg(&parts, &setup).expect("demo svg fits");
        assert!(s.starts_with("<svg") && s.contains("<ellipse"));
    }

    /// Note onsets (pitch count of every chord that is not a tie continuation).
    fn note_starts(parts: &[Part]) -> usize {
        parts.iter().flat_map(|p| &p.measures).flat_map(|m| &m.items).filter(|i| i.tie_stop.is_empty()).map(|i| i.pitches.len()).sum()
    }

    #[test]
    fn bars_shorter_than_a_sixteenth_keep_every_note() {
        let base = crate::demo::demo_engine();
        let baseline = note_starts(&layout(base.session(), &[]));
        assert!(baseline > 0, "demo has notes");
        for (n, d) in [(1, 32), (1, 64), (2, 64), (3, 64)] {
            for mid in [false, true] {
                let mut e = crate::demo::demo_engine();
                let tick = if mid { e.session().tempo.bar_start_tick(5) } else { 0 };
                e.session_mut().tempo.set_meter(tick, n, d).expect("valid meter");
                let parts = layout(e.session(), &[]);
                assert!(parts.iter().all(|p| !p.measures.is_empty()), "{n}/{d} mid={mid}: empty part");
                assert_eq!(note_starts(&parts), baseline, "{n}/{d} mid={mid}: notes lost");
                for p in &parts {
                    for m in &p.measures {
                        let units: u32 = m.items.iter().map(|i| i.units).sum();
                        // The written meter matches the measure's content (divisions are sixteenths).
                        assert_eq!(units * m.denominator, 16 * m.numerator, "{n}/{d} mid={mid}: meter/content mismatch");
                    }
                }
                let setup = ScoreSetup::from_session(e.session());
                let x = musicxml(&parts, &setup).expect("musicxml fits");
                assert!(x.contains("<pitch>"), "{n}/{d} mid={mid}: musicxml has no notes");
                let s = svg(&parts, &setup).expect("svg fits");
                assert!(s.contains("<ellipse"), "{n}/{d} mid={mid}: svg has no notes");
            }
        }
    }

    #[test]
    fn bars_of_a_sixteenth_a_32nd_and_a_64th_in_a_row_keep_a_contiguous_grid() {
        let base = crate::demo::demo_engine();
        let baseline = note_starts(&layout(base.session(), &[]));
        let mut e = crate::demo::demo_engine();
        // Bars 5 to 8 are 1/16, 1/32, 1/64 and 3/64 long, then 4/4 resumes.
        for (bar, (n, d)) in (5..).zip([(1, 16), (1, 32), (1, 64), (3, 64), (4, 4)]) {
            let tick = e.session().tempo.bar_start_tick(bar);
            e.session_mut().tempo.set_meter(tick, n, d).expect("valid meter");
        }
        let grid = measure_grid(e.session(), i64::MAX);
        assert_eq!(grid.first().map(|m| m.0), Some(0));
        for w in grid.windows(2) {
            assert_eq!(w[0].0 + w[0].1, w[1].0, "measures leave no gap or overlap: {w:?}");
        }
        assert_eq!(note_starts(&layout(e.session(), &[])), baseline, "notes lost");
    }

    #[test]
    fn output_is_bounded_by_byte_budget() {
        // A part with many notes must not produce an unbounded document.
        let bars: Vec<_> = (0..100).map(|i| (i * 16, 16, 4, 4)).collect();
        let mut notes = Vec::new();
        for i in 0..2000 {
            notes.push((i * 2, i * 2 + 1, 60 + (i % 24) as u8));
        }
        let measures = fill(&bars, &notes);
        let part = Part { name: "dense".into(), bass: false, measures };
        let setup = ScoreSetup { title: "t".into(), composer: String::new(), bars_per_system: 4, show_track_names: false };
        let s = svg(&[part], &setup);
        assert!(s.is_ok(), "dense but bounded score fits");
        let s = s.unwrap();
        assert!(s.len() <= MAX_OUTPUT_BYTES);
    }

    #[test]
    fn oversize_score_is_refused_not_aborted() {
        // Many dense parts drive the output past the byte budget: the call must return an error,
        // not grow a multi-GB string or abort. Use the budgeted entry points with a tiny budget so
        // the test exercises the over-budget path without allocating 256 MiB of score, and covers
        // both the per-measure checks and the header/staff-only growth.
        let bars: Vec<_> = (0..100).map(|i| (i * 16, 16, 4, 4)).collect();
        let mut notes = Vec::new();
        for i in 0..2000 {
            let onset = i * 2;
            notes.push((onset, onset + 1, 60 + (i % 24) as u8));
        }
        let measures = fill(&bars, &notes);
        let part = Part { name: "dense".into(), bass: false, measures };
        let setup = ScoreSetup { title: "t".into(), composer: String::new(), bars_per_system: 1, show_track_names: true };
        // Enough copies of the dense part to exceed a tiny budget.
        let parts: Vec<Part> = (0..64).map(|i| Part { name: format!("part{i}"), ..part.clone() }).collect();
        let tiny = 1024;
        let err = svg_budgeted(&parts, &setup, tiny).unwrap_err();
        assert!(err.contains("score too large"), "{err}");

        // MusicXML needs a budget that clears the header/part-list but trips in the measures, so
        // the per-measure check is what refuses the document (this test used to fail on the
        // part-list check alone).
        let boundless = usize::MAX;
        // The header plus part-list exactly as `parse` writes it, but with no measures: that is
        // the size a budget must clear before the per-measure check is reached.
        let header_parts: Vec<Part> = parts.iter().map(|p| Part { name: p.name.clone(), bass: p.bass, measures: Vec::new() }).collect();
        let header = musicxml_budgeted(&header_parts, &setup, boundless).map_or(0, |x| x.len());
        let full = musicxml_budgeted(&parts, &setup, boundless).map_or(0, |x| x.len());
        assert!(header > 0, "the bare header fits any budget");
        assert!(full > header, "the measures add output ({full} vs {header})");
        // A budget above the bare header but below the completed document must be refused by the
        // per-measure check.
        let between = header.saturating_add((full.saturating_sub(header)) / 2);
        assert!(between > header && between < full, "budget sits between header and document");
        // The header alone fits that budget, so the refusal below comes from the measures.
        assert!(musicxml_budgeted(&header_parts, &setup, between).is_ok(), "header fits the mid budget");
        let err = musicxml_budgeted(&parts, &setup, between).unwrap_err();
        assert!(err.contains("score too large"), "{err}");
        // And a header that does not fit is refused before any measure is built.
        let err = musicxml_budgeted(&parts, &setup, tiny).unwrap_err();
        assert!(err.contains("score too large"), "{err}");
    }

    #[test]
    fn item_cap_keeps_the_measure_duration() {
        // A 64/1 bar (256 sixteenths) with one note per sixteenth needs 256 items: over the cap.
        // What the cap discards must come back as rests, so the bar still fills completely and the
        // SVG layout denominator stays right.
        let bars = vec![(0i64, 256i64, 64u32, 4u32)];
        let notes: Vec<(i64, i64, u8)> = (0..256).map(|i| (i, i + 1, 60)).collect();
        let measures = fill(&bars, &notes);
        assert_eq!(measures.len(), 1);
        let m = &measures[0];
        assert!(m.items.len() <= MAX_ITEMS_PER_MEASURE, "capped at {MAX_ITEMS_PER_MEASURE}");
        let total: u32 = m.items.iter().map(|i| i.units).sum();
        assert_eq!(total, 256, "the bar still lasts 256 sixteenths");
        assert!(m.items.iter().any(|i| i.pitches.is_empty()), "the discarded suffix became rests");
    }

    #[test]
    fn bars_per_system_is_held_to_the_supported_range() {
        let setup = ScoreSetup { title: "t".into(), composer: String::new(), bars_per_system: u32::MAX, show_track_names: false };
        let part = Part { name: "p".into(), bass: false, measures: vec![Measure { numerator: 4, denominator: 4, items: Vec::new() }] };
        let out = svg_budgeted(std::slice::from_ref(&part), &setup, 1 << 20).unwrap();
        assert_eq!(out.matches("stroke-width=\"1\"").count(), 16, "sixteen barlines, not billions");
    }

    #[test]
    fn oversized_title_is_refused_by_the_header_check() {
        // An oversized part name/title must be caught by the header check even with no measures:
        // the escaped copy alone exceeds the budget. (A 54 MiB title blows past 64 KiB of escaped
        // text without touching the per-measure loop.)
        let setup = ScoreSetup { title: "&".repeat(64 * 1024), composer: "c".repeat(64 * 1024), bars_per_system: 4, show_track_names: false };
        let err = musicxml_budgeted(&[], &setup, 1024).unwrap_err();
        assert!(err.contains("score too large"), "{err}");
        let err = svg_budgeted(&[], &setup, 1024).unwrap_err();
        assert!(err.contains("score too large"), "{err}");
    }

    #[test]
    fn exports_drop_characters_xml_forbids() {
        let e = crate::demo::demo_engine();
        let mut parts = layout(e.session(), &[]);
        parts[0].name = "Lead\u{1}1\u{FFFE}".to_string();
        let mut setup = ScoreSetup::from_session(e.session());
        setup.title = "T\u{2}itle".to_string();
        setup.composer = "C\u{3}omp".to_string();
        for out in [musicxml(&parts, &setup).expect("musicxml fits"), svg(&parts, &setup).expect("svg fits")] {
            let bad: Vec<char> =
                out.chars().filter(|c| (*c < ' ' && !matches!(c, '\n' | '\t' | '\r')) || matches!(c, '\u{FFFE}' | '\u{FFFF}')).collect();
            assert!(bad.is_empty(), "forbidden characters: {bad:?}");
        }
    }
}
