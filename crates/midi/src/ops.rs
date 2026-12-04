//! MIDI editing operations (Event Operations): quantize, transpose, velocity, duration, split.
//!
//! All operations work in place on a slice of notes and never change the slice length, so they
//! can be applied to a selection. Randomised operations use a deterministic [`XorShift`] seeded
//! with [`DEFAULT_SEED`] (or an explicit seed via the `*_with_seed` variants).

use crate::{CtrlKind, Note, Sequence, XorShift};

/// Seed used by [`quantize`] and [`change_velocity`] for their random components.
pub const DEFAULT_SEED: u64 = 0x5EED_50DC_4AF7_0001;

fn unit(x: f32) -> f64 {
    if x.is_finite() { f64::from(x).clamp(0.0, 1.0) } else { 0.0 }
}

fn round_i64(x: f64) -> i64 {
    if x.is_finite() { x.round().clamp(i64::MIN as f64, i64::MAX as f64) as i64 } else { 0 }
}

/// Options for [`quantize`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QuantizeOptions {
    /// Grid spacing in ticks (e.g. 240 = 1/16 note at 960 PPQ). Values <= 0 make quantize a no-op.
    pub grid_ticks: i64,
    /// Signed offset of the first grid line, in ticks. Swing parity follows this origin.
    pub origin_ticks: i64,
    /// How far notes move towards the grid line, 0..=1 (1 = all the way).
    pub strength: f32,
    /// Swing, 0..=1: every second grid line is delayed by `swing * grid / 3`, so 1.0 gives a
    /// triplet feel.
    pub swing: f32,
    /// Only notes within this fraction of half a grid step of their target are moved
    /// (1 = all notes).
    pub include_within: f32,
    /// Notes closer than this fraction of half a grid step to their target are left alone
    /// (0 = none excluded).
    pub exclude_within: f32,
    /// Quantize note attacks. With this off, thresholds and randomization apply to releases.
    pub quantize_starts: bool,
    /// Quantize note releases to the grid.
    pub quantize_ends: bool,
    /// Keep each note's length when its start moves (otherwise the end stays put). Ignored when
    /// `quantize_ends` is set.
    pub preserve_duration: bool,
    /// Random offset after quantizing, 0..=1 fraction of half a grid step.
    pub random: f32,
}

impl Default for QuantizeOptions {
    fn default() -> Self {
        Self {
            grid_ticks: 240,
            origin_ticks: 0,
            strength: 1.0,
            swing: 0.0,
            include_within: 1.0,
            exclude_within: 0.0,
            quantize_starts: true,
            quantize_ends: false,
            preserve_duration: true,
            random: 0.0,
        }
    }
}

/// The shifted, swung grid line nearest to `t`.
fn nearest_line(t: i64, grid: i64, origin: i64, swing: f64) -> i64 {
    let swing_off = i128::from(round_i64(swing * grid as f64 / 3.0));
    let (grid, origin) = (i128::from(grid), i128::from(origin));
    let k = (i128::from(t) - origin + grid / 2).div_euclid(grid);
    let mut best = i64::MAX;
    let mut best_d = u64::MAX;
    for kk in [k - 1, k, k + 1] {
        let line = origin + kk * grid + if kk.rem_euclid(2) == 1 { swing_off } else { 0 };
        let line = line.clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64;
        let d = line.abs_diff(t);
        if d < best_d {
            best_d = d;
            best = line;
        }
    }
    best
}

impl QuantizeOptions {
    /// The nearest line on this shifted, swung grid, when the spacing is positive.
    pub fn nearest_grid_line(&self, tick: i64) -> Option<i64> {
        (self.grid_ticks > 0).then(|| nearest_line(tick, self.grid_ticks, self.origin_ticks, unit(self.swing)))
    }

    /// Whether `tick` is an exact line on this shifted, swung grid.
    pub fn is_grid_line(&self, tick: i64) -> bool {
        self.nearest_grid_line(tick) == Some(tick)
    }
}

/// Quantizes the configured note attacks and releases to a grid. See [`QuantizeOptions`].
pub fn quantize(notes: &mut [Note], opts: &QuantizeOptions) {
    quantize_with_seed(notes, opts, DEFAULT_SEED);
}

/// [`quantize`] with an explicit seed for the `random` component.
pub fn quantize_with_seed(notes: &mut [Note], opts: &QuantizeOptions, seed: u64) {
    let grid = opts.grid_ticks;
    if grid <= 0 || (!opts.quantize_starts && !opts.quantize_ends) {
        return;
    }
    let strength = unit(opts.strength);
    let swing = unit(opts.swing);
    let include = unit(opts.include_within);
    let exclude = unit(opts.exclude_within);
    let random = unit(opts.random);
    let half = grid as f64 / 2.0;
    let mut rng = XorShift::new(seed);

    for n in notes.iter_mut() {
        let old_start = n.start;
        let old_end = n.end();
        let anchor = if opts.quantize_starts { old_start } else { old_end };
        let target = nearest_line(anchor, grid, opts.origin_ticks, swing);
        let d = target.saturating_sub(anchor);
        let dist = d.unsigned_abs() as f64;
        if include < 1.0 && dist > include * half {
            continue;
        }
        if dist < exclude * half {
            continue;
        }
        let mut new_position = anchor.saturating_add(round_i64(d as f64 * strength));
        if random > 0.0 {
            new_position = new_position.saturating_add(round_i64(rng.next_signed() * random * half));
        }
        if !opts.quantize_starts {
            n.length = new_position.saturating_sub(old_start).max(1);
            continue;
        }
        let new_start = new_position;
        n.start = new_start;
        n.length = if opts.quantize_ends {
            let end_target = nearest_line(old_end, grid, opts.origin_ticks, swing);
            let new_end = old_end.saturating_add(round_i64(end_target.saturating_sub(old_end) as f64 * strength));
            new_end.saturating_sub(new_start)
        } else if opts.preserve_duration {
            n.length
        } else {
            old_end.saturating_sub(new_start)
        }
        .max(1);
    }
}

/// Transposes notes by `semitones`. Pitches are **clamped** to 0..=127 (notes are never
/// dropped, so the slice length is unchanged); notes pushed past either end pile up on 0 or 127.
pub fn transpose(notes: &mut [Note], semitones: i32) {
    for n in notes.iter_mut() {
        n.pitch = i32::from(n.pitch).saturating_add(semitones).clamp(0, 127) as u8;
    }
}

/// A major or natural-minor scale from a session key signature.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct DiatonicKey {
    tonic: i64,
    minor: bool,
}

impl DiatonicKey {
    /// Recognizes key signatures such as C major, F♯ minor, Bb, and Am.
    pub fn parse(signature: &str) -> Option<Self> {
        let mut chars = signature.trim().chars();
        let tonic: i64 = match chars.next()?.to_ascii_uppercase() {
            'C' => 0,
            'D' => 2,
            'E' => 4,
            'F' => 5,
            'G' => 7,
            'A' => 9,
            'B' => 11,
            _ => return None,
        };
        let (accidental, mode) = match chars.as_str().strip_prefix(['♯', '#']) {
            Some(mode) => (1, mode),
            None => match chars.as_str().strip_prefix(['♭', 'b']) {
                Some(mode) => (-1, mode),
                None => (0, chars.as_str()),
            },
        };
        let minor = match mode.trim().to_ascii_lowercase().as_str() {
            "" | "maj" | "major" => false,
            "m" | "min" | "minor" => true,
            _ => return None,
        };
        Some(Self { tonic: (tonic + accidental).rem_euclid(12), minor })
    }

    /// Moves a pitch by scale degrees, retaining a chromatic offset above its lower scale tone.
    pub fn transpose(self, pitch: u8, degrees: i32) -> u8 {
        let scale = if self.minor { [0, 2, 3, 5, 7, 8, 10] } else { [0, 2, 4, 5, 7, 9, 11] };
        let relative = i64::from(pitch) - self.tonic;
        let chromatic = relative.rem_euclid(12);
        let degree = scale.partition_point(|&interval| interval <= chromatic).saturating_sub(1);
        let accidental = chromatic - scale[degree];
        let target = relative.div_euclid(12) * 7 + degree as i64 + i64::from(degrees);
        let pitch = self.tonic + target.div_euclid(7) * 12 + scale[target.rem_euclid(7) as usize] + accidental;
        pitch.clamp(0, 127) as u8
    }
}

/// Velocity change for [`change_velocity`]. Results are clamped to 1..=127.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum VelocityOp {
    Set(u8),
    Add(i32),
    /// Multiply (non-finite factors leave velocities unchanged).
    Scale(f32),
    /// Clamp into `min..=max` (bounds are swapped if reversed).
    Limit {
        min: u8,
        max: u8,
    },
    /// Linear ramp over the notes' time span: the earliest note gets `from`, the latest `to`.
    Ramp {
        from: u8,
        to: u8,
    },
    /// Random offset of up to ± the amount.
    Humanize(u8),
}

fn clamp_vel(v: i64) -> u8 {
    v.clamp(1, 127) as u8
}

/// Changes note-on velocities. See [`VelocityOp`].
pub fn change_velocity(notes: &mut [Note], op: VelocityOp) {
    change_velocity_with_seed(notes, op, DEFAULT_SEED);
}

/// [`change_velocity`] with an explicit seed for [`VelocityOp::Humanize`].
pub fn change_velocity_with_seed(notes: &mut [Note], op: VelocityOp, seed: u64) {
    match op {
        VelocityOp::Set(v) => notes.iter_mut().for_each(|n| n.velocity = clamp_vel(i64::from(v))),
        VelocityOp::Add(d) => notes.iter_mut().for_each(|n| n.velocity = clamp_vel(i64::from(n.velocity) + i64::from(d))),
        VelocityOp::Scale(f) => {
            if f.is_finite() {
                notes.iter_mut().for_each(|n| n.velocity = clamp_vel(round_i64(f64::from(n.velocity) * f64::from(f))));
            }
        }
        VelocityOp::Limit { min, max } => {
            let (lo, hi) = if min <= max { (min, max) } else { (max, min) };
            notes.iter_mut().for_each(|n| n.velocity = clamp_vel(i64::from(n.velocity.clamp(lo, hi))));
        }
        VelocityOp::Ramp { from, to } => {
            let first = notes.iter().map(|n| n.start).min().unwrap_or(0);
            let last = notes.iter().map(|n| n.start).max().unwrap_or(0);
            let span = (i128::from(last) - i128::from(first)) as f64;
            for n in notes.iter_mut() {
                let offset = (i128::from(n.start) - i128::from(first)) as f64;
                let t = if span > 0.0 { offset / span } else { 0.0 };
                let v = f64::from(from) + (f64::from(to) - f64::from(from)) * t;
                n.velocity = clamp_vel(round_i64(v));
            }
        }
        VelocityOp::Humanize(amount) => {
            let mut rng = XorShift::new(seed);
            for n in notes.iter_mut() {
                let d = round_i64(rng.next_signed() * f64::from(amount));
                n.velocity = clamp_vel(i64::from(n.velocity) + d);
            }
        }
    }
}

/// Ordered note-on velocity transform. Random offsets are symmetric in MIDI velocity units.
#[derive(Debug, Clone, Copy)]
pub struct VelocityTransform {
    pub scale: f32,
    pub offset: i32,
    pub random: u8,
    pub min: u8,
    pub max: u8,
}

/// Scale and offset each velocity, add bounded random variation, then enforce the output limits.
pub fn transform_velocity(notes: &mut [Note], settings: VelocityTransform, seed: u64) {
    let lo = clamp_vel(i64::from(settings.min.min(settings.max)));
    let hi = clamp_vel(i64::from(settings.min.max(settings.max)));
    let scale = if settings.scale.is_finite() { settings.scale } else { 1.0 };
    let mut rng = XorShift::new(seed);
    for note in notes {
        let scaled = round_i64(f64::from(note.velocity) * f64::from(scale));
        let random = round_i64(rng.next_signed() * f64::from(settings.random));
        note.velocity = scaled.saturating_add(i64::from(settings.offset)).saturating_add(random).clamp(i64::from(lo), i64::from(hi)) as u8;
    }
}

/// Offsets note-off velocities, which may range from 0 to 127.
pub fn offset_release_velocity(notes: &mut [Note], offset: i32) {
    for note in notes {
        note.release_velocity = i32::from(note.release_velocity).saturating_add(offset).clamp(0, 127) as u8;
    }
}

struct SustainSpan {
    down: i64,
    up: i64,
    controls: std::ops::RangeInclusive<usize>,
    used: bool,
}

/// Converts complete sustain-pedal holds to longer notes on the same channel.
/// Returns the number of extended notes and removed CC64 events.
pub fn bake_sustain(sequence: &mut Sequence, clip_end: i64, remove_processed: bool) -> (usize, usize) {
    let mut controls: [Vec<_>; 16] = std::array::from_fn(|_| Vec::new());
    for (index, event) in sequence.ctrls.iter().enumerate() {
        if event.kind == CtrlKind::Cc(64)
            && event.tick <= clip_end
            && let Some(channel) = controls.get_mut(usize::from(event.channel))
        {
            channel.push((event.tick, index, event.value >= 64));
        }
    }
    let mut spans: [Vec<SustainSpan>; 16] = std::array::from_fn(|_| Vec::new());
    for (controls, spans) in controls.iter_mut().zip(&mut spans) {
        controls.sort_by_key(|&(tick, _, _)| tick);
        let mut first = None;
        for (index, &(tick, _, down)) in controls.iter().enumerate() {
            if down {
                first.get_or_insert(index);
            } else if let Some(start) = first.take() {
                spans.push(SustainSpan { down: controls[start].0, up: tick, controls: start..=index, used: false });
            }
        }
    }

    let mut extended = 0;
    for note in &mut sequence.notes {
        let Some(spans) = spans.get_mut(usize::from(note.channel)) else { continue };
        let end = note.end();
        let last_down = spans.partition_point(|span| span.down <= end);
        if let Some(span) = last_down.checked_sub(1).and_then(|index| spans.get_mut(index))
            && end < span.up
        {
            note.length = span.up.saturating_sub(note.start);
            span.used = true;
            extended += 1;
        }
    }
    if extended == 0 || !remove_processed {
        return (extended, 0);
    }

    let mut remove = vec![false; sequence.ctrls.len()];
    for (controls, spans) in controls.iter().zip(spans) {
        for span in spans.into_iter().filter(|span| span.used) {
            for (_, index, _) in &controls[span.controls] {
                remove[*index] = true;
            }
        }
    }
    let before = sequence.ctrls.len();
    let mut index = 0;
    sequence.ctrls.retain(|_| {
        let keep = !remove[index];
        index += 1;
        keep
    });
    (extended, before - sequence.ctrls.len())
}

/// Shape of a duration ramp between its first and last note onsets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DurationCurve {
    Linear,
    EaseIn,
    EaseOut,
}

impl DurationCurve {
    pub const ALL: [Self; 3] = [Self::Linear, Self::EaseIn, Self::EaseOut];

    pub const fn id(self) -> &'static str {
        match self {
            Self::Linear => "linear",
            Self::EaseIn => "ease_in",
            Self::EaseOut => "ease_out",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Linear => "Linear",
            Self::EaseIn => "Ease in",
            Self::EaseOut => "Ease out",
        }
    }

    fn fraction(self, progress: f64) -> f64 {
        match self {
            Self::Linear => progress,
            Self::EaseIn => progress * progress,
            Self::EaseOut => progress * (2.0 - progress),
        }
    }
}

/// Duration change for [`change_duration`]. Lengths are always kept >= 1 tick.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DurationOp {
    Set(i64),
    Add(i64),
    /// Multiply (non-finite factors leave lengths unchanged).
    Scale(f32),
    /// Interpolate lengths from the first onset to the last by elapsed musical ticks.
    Ramp {
        from: i64,
        to: i64,
        curve: DurationCurve,
    },
    /// Each note ends `gap` ticks before the next later note start (any pitch). A negative gap
    /// makes the notes overlap. The last note(s) keep their length.
    Legato {
        gap: i64,
    },
    /// Shortens notes so they end no later than the next note of the same pitch and channel.
    RemoveOverlap,
    /// Shortens overlapping notes of the same pitch and channel, leaving up to `gap` ticks.
    RemoveOverlapWithGap {
        gap: i64,
    },
}

/// Changes note lengths. See [`DurationOp`].
pub fn change_duration(notes: &mut [Note], op: DurationOp) {
    match op {
        DurationOp::Set(l) => notes.iter_mut().for_each(|n| n.length = l.max(1)),
        DurationOp::Add(d) => notes.iter_mut().for_each(|n| n.length = n.length.saturating_add(d).max(1)),
        DurationOp::Scale(f) => {
            if f.is_finite() {
                notes.iter_mut().for_each(|n| n.length = round_i64(n.length as f64 * f64::from(f)).max(1));
            }
        }
        DurationOp::Ramp { from, to, curve } => ramp_duration(notes, from.max(1), to.max(1), curve),
        DurationOp::Legato { gap } => {
            let mut starts: Vec<i64> = notes.iter().map(|n| n.start).collect();
            starts.sort_unstable();
            starts.dedup();
            for n in notes.iter_mut() {
                let idx = starts.partition_point(|&s| s <= n.start);
                if let Some(&next) = starts.get(idx) {
                    n.length = next.saturating_sub(gap).saturating_sub(n.start).max(1);
                }
            }
        }
        DurationOp::RemoveOverlap => trim_overlaps(notes, 0),
        DurationOp::RemoveOverlapWithGap { gap } => trim_overlaps(notes, gap.max(0)),
    }
}

fn ramp_duration(notes: &mut [Note], from: i64, to: i64, curve: DurationCurve) {
    let Some(first) = notes.iter().map(|note| note.start).min() else { return };
    let last = notes.iter().map(|note| note.start).max().unwrap_or(first);
    let span = (i128::from(last) - i128::from(first)) as f64;
    for note in notes {
        note.length = if note.start == first {
            from
        } else if note.start == last {
            to
        } else {
            let elapsed = (i128::from(note.start) - i128::from(first)) as f64;
            let fraction = curve.fraction(elapsed / span);
            round_i64(from as f64 + (to as f64 - from as f64) * fraction).clamp(from.min(to), from.max(to))
        };
    }
}

fn trim_overlaps(notes: &mut [Note], gap: i64) {
    let mut order: Vec<usize> = (0..notes.len()).collect();
    order.sort_by_key(|&i| notes.get(i).map(|n| (n.channel, n.pitch, n.start)));
    for w in order.windows(2) {
        let (Some(&a), Some(&b)) = (w.first(), w.get(1)) else { continue };
        let Some(&nb) = notes.get(b) else { continue };
        if let Some(na) = notes.get_mut(a)
            && na.channel == nb.channel
            && na.pitch == nb.pitch
            && na.end() > nb.start
        {
            na.length = nb.start.saturating_sub(gap).saturating_sub(na.start).max(1);
        }
    }
}

/// Select/Split Notes by pitch: returns `(notes with pitch in pitch_from..=pitch_to, the rest)`,
/// both in input order. The bounds are swapped if reversed.
pub fn split_notes(notes: &[Note], pitch_from: u8, pitch_to: u8) -> (Vec<Note>, Vec<Note>) {
    let (lo, hi) = if pitch_from <= pitch_to { (pitch_from, pitch_to) } else { (pitch_to, pitch_from) };
    notes.iter().partition(|n| (lo..=hi).contains(&n.pitch))
}
