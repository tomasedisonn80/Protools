use super::{AutoParam, Samples, Session, TICKS_PER_QUARTER, Track, Transport, db_to_gain};
use soundcraft_dsp::MIN_DB;
use soundcraft_model::{AutomationLane, AutomationLaneAccess::Read, EditState, automation_lane_enabled};

pub(crate) mod surround;

/// Companion plug-in transport at one project sample (also used for offline audition).
pub fn transport_at(s: &Session, pos: Samples, playing: bool, recording: bool) -> Transport {
    let sr = s.sample_rate;
    let ticks = Some(s.tempo.samples_to_ticks_f(pos, sr)).filter(|t| t.is_finite()).unwrap_or(0.0);
    let tick = ticks.floor() as i64;
    let meter = s.tempo.meter_at_tick(tick);
    let bar = s.tempo.bar_beat_at_tick(tick).bar;
    let q = TICKS_PER_QUARTER as f64;
    Transport {
        playing,
        recording,
        tempo: s.tempo.tempo_at_tick(tick),
        numerator: meter.numerator,
        denominator: meter.denominator,
        samples: pos,
        seconds: pos as f64 / sr.as_f64().max(1.0),
        quarters: ticks / q,
        bar_start: s.tempo.bar_start_tick(bar) as f64 / q,
        bar: bar - 1,
    }
}

/// One term of a fader's level in dB: a fixed value, or an automation lane (with its default).
#[derive(Clone, Copy)]
pub(crate) enum Level<'a> {
    Fixed(f32),
    Lane(&'a AutomationLane, f32),
}

impl Level<'_> {
    fn at(&self, pos: Samples) -> f32 {
        match self {
            Level::Fixed(v) => *v,
            Level::Lane(l, default) => l.value_at(pos, *default),
        }
    }

    /// The lane's first breakpoint after `pos`. Up to it, the level is linear in time.
    fn next_point(&self, pos: Samples) -> Option<Samples> {
        match self {
            Level::Fixed(_) => None,
            Level::Lane(l, _) => l.points.get(l.points.partition_point(|p| p.at <= pos)).map(|p| p.at),
        }
    }
}

/// A track's volume: its automation lane when the mode reads it, else the fader.
pub(crate) fn volume_level<'a>(t: &'a Track, edit: &soundcraft_model::EditState) -> Level<'a> {
    if soundcraft_model::automation_volume_reads(edit, t)
        && let Some(l) = t.lane(&AutoParam::Volume)
        && !l.points.is_empty()
    {
        return Level::Lane(l, t.mixer.volume_db);
    }
    Level::Fixed(t.mixer.volume_db)
}

/// A stored relative fader offset in dB.
fn trim_level<'a>(t: &'a Track, edit: &EditState) -> Level<'a> {
    soundcraft_model::volume_trim_lane(t)
        .filter(|lane| {
            !edit.flag(soundcraft_model::AUTOMATION_SUSPENDED) && !lane.points.is_empty() && automation_lane_enabled(edit, Read, t.id, &lane.param)
        })
        .map_or(Level::Fixed(0.0), |lane| Level::Lane(lane, 0.0))
}

/// The base fader and its relative trim as read by the mixer. The result is the track's
/// fader gain before VCA offsets, mute, panning, and output routing.
#[derive(Clone, Copy)]
pub struct FaderAutomation<'a> {
    pub(crate) levels: [Level<'a>; 2],
    pub(crate) max_db: f32,
}

#[derive(Clone, Copy)]
pub struct FaderAutomationSample {
    pub base_db: f32,
    pub trim_db: f32,
    pub effective_db: f32,
    pub gain: f32,
}

impl<'a> FaderAutomation<'a> {
    pub fn new(track: &'a Track, edit: &soundcraft_model::EditState) -> Self {
        let levels = [volume_level(track, edit), trim_level(track, edit)];
        let max_db = if track.kind == soundcraft_model::TrackKind::Master { 200.0 } else { 12.0 };
        Self { levels, max_db }
    }

    pub fn at(&self, pos: Samples) -> FaderAutomationSample {
        let [base_db, trim_db] = self.levels.map(|level| level.at(pos));
        let db = base_db + trim_db;
        let effective_db = if db.is_nan() { MIN_DB } else { db.clamp(MIN_DB, self.max_db) };
        FaderAutomationSample { base_db, trim_db, effective_db, gain: gain(db, self.max_db) }
    }

    pub fn max_db(&self) -> f32 {
        self.max_db
    }

    pub fn next_breakpoint(&self, pos: Samples) -> Option<Samples> {
        self.levels.iter().filter_map(|level| level.next_point(pos)).min()
    }
}

/// The automation terms that offset a VCA member's own volume lane.
pub struct VcaMemberLevel<'a> {
    member: FaderAutomation<'a>,
    master: Level<'a>,
}

impl<'a> VcaMemberLevel<'a> {
    pub fn new(session: &'a Session, member: &'a Track) -> Option<Self> {
        let master = session.track(soundcraft_model::TrackId(member.mixer.vca?))?;
        if master.kind != soundcraft_model::TrackKind::Vca {
            return None;
        }
        Some(Self { member: FaderAutomation::new(member, &session.edit), master: volume_level(master, &session.edit) })
    }

    pub fn offset_at(&self, at: Samples) -> f32 {
        self.member.levels[1].at(at) + self.master.at(at)
    }

    pub fn effective_at(&self, at: Samples) -> f32 {
        self.member.levels[0].at(at) + self.offset_at(at)
    }

    pub fn next_offset_breakpoint(&self, at: Samples) -> Option<Samples> {
        [self.member.levels[1], self.master].iter().filter_map(|level| level.next_point(at)).min()
    }
}

/// Calls `f(i, j, d0, d1)` for each stretch `i..=j` of the block at `pos` over which the sum of
/// `levels` is linear in dB, with its values at `i` and `j`. Lanes are linear between breakpoints,
/// so a stretch ends at the next breakpoint or at the block's last frame.
fn for_each_segment(levels: &[Level<'_>], pos: Samples, frames: usize, mut f: impl FnMut(usize, usize, f32, f32)) {
    let db = |at: Samples| levels.iter().map(|l| l.at(at)).sum::<f32>();
    let last = frames.saturating_sub(1);
    let mut i = 0usize;
    while i < frames {
        let at = pos.saturating_add(i as i64);
        let j = levels
            .iter()
            .filter_map(|l| l.next_point(at))
            .min()
            .map_or(last, |k| usize::try_from(k.saturating_sub(pos)).map_or(last, |j| j.min(last)));
        f(i, j, db(at), db(pos.saturating_add(j as i64)));
        i = j + 1;
    }
}

/// Multiplies `x` by a gain that goes from `d0` dB at its first sample to `d1` dB at its last,
/// linearly in dB, capped at `max_db` and silent at or below [`MIN_DB`] (or NaN), as `db_to_gain`
/// would give it sample by sample. Linear in dB is geometric in gain, so the ramp steps by one ratio
/// instead of converting every sample; the ends are converted exactly.
pub(crate) fn scale(x: &mut [f32], d0: f32, d1: f32, max_db: f32) {
    let Some(n) = x.len().checked_sub(1) else { return };
    // Match db_to_gain's ceiling even when the caller requests no fader cap.
    let max_db = max_db.min(200.0);
    if d0.is_nan() || d1.is_nan() {
        x.fill(0.0);
        return;
    }
    if d0 == d1 || n == 0 {
        let g = gain(d0, max_db);
        x.iter_mut().for_each(|v| *v *= g);
        return;
    }
    // Extreme finite trim values can underflow or overflow the geometric recurrence.
    // Convert those rare ramps directly so an inaudible prefix can recover normally.
    if !(-1000.0..=1000.0).contains(&d0) || !(-1000.0..=1000.0).contains(&d1) {
        for (i, v) in x.iter_mut().enumerate() {
            let t = i as f64 / n as f64;
            let db = if i == 0 {
                f64::from(d0)
            } else if i == n {
                f64::from(d1)
            } else {
                f64::from(d0) * (1.0 - t) + f64::from(d1) * t
            };
            *v *= gain(db as f32, max_db);
        }
        return;
    }
    let step = (f64::from(d1) - f64::from(d0)) / n as f64;
    let ratio = 10f64.powf(step / 20.0);
    let (floor, cap) = (f64::from(MIN_DB), f64::from(max_db));
    let gcap = f64::from(db_to_gain(max_db));
    let (mut d, mut g) = (f64::from(d0), 10f64.powf(f64::from(d0) / 20.0));
    if let Some((first, rest)) = x.split_first_mut() {
        *first *= gain(d0, max_db);
        if let Some((last, mid)) = rest.split_last_mut() {
            for v in mid {
                d += step;
                g *= ratio;
                let gd = if d.is_nan() || d <= floor {
                    0.0
                } else if d >= cap {
                    gcap
                } else {
                    g
                };
                *v *= gd as f32;
            }
            *last *= gain(d1, max_db);
        }
    }
}

/// The gain of `db`, at most `max_db`.
fn gain(db: f32, max_db: f32) -> f32 {
    if db.is_nan() { 0.0 } else { db_to_gain(db.min(max_db)) }
}

/// Fader gain over the block at `pos`, read at every frame: multiplies `buf`'s channels by the
/// gain of the sum of `levels` (dB, at most `max_db`).
pub(crate) fn apply_gain(levels: &[Level<'_>], pos: Samples, frames: usize, max_db: f32, buf: &mut [Vec<f32>]) {
    for_each_segment(levels, pos, frames, |i, j, d0, d1| {
        for c in buf.iter_mut() {
            if let Some(x) = c.get_mut(i..=j) {
                scale(x, d0, d1, max_db);
            }
        }
    });
}

/// [`apply_gain`] from `src` into `dst`.
pub(crate) fn copy_with_gain(levels: &[Level<'_>], pos: Samples, frames: usize, max_db: f32, src: &[Vec<f32>], dst: &mut [Vec<f32>]) {
    for_each_segment(levels, pos, frames, |i, j, d0, d1| {
        for (d, s) in dst.iter_mut().zip(src) {
            if let (Some(d), Some(s)) = (d.get_mut(i..=j), s.get(i..=j)) {
                d.copy_from_slice(s);
                scale(d, d0, d1, max_db);
            }
        }
    });
}

pub(crate) fn pan_at(t: &Track, idx: usize, pos: Samples, suspended: bool, edit: &EditState) -> f32 {
    let base = t.mixer.pan.get(idx).copied().unwrap_or(if idx == 0 { 0.0 } else { 1.0 });
    if !suspended
        && t.mixer.automation_mode.reads()
        && let Some(l) = t.lane(&AutoParam::Pan(u8::try_from(idx).unwrap_or(0)))
        && !l.points.is_empty()
        && automation_lane_enabled(edit, Read, t.id, &l.param)
    {
        return l.value_at(pos, base);
    }
    base
}

/// Pan automation is read on a grid of [`PAN_STEP`] timeline samples rather than once per block,
/// so playback (callback-sized blocks) and bounces (1024-frame blocks) pan identically.
const PAN_STEP: Samples = 64;

/// The position to read the pan at for the frames from `start` of the block at `pos`, and the end
/// of the frames that share it. Without pan automation the whole block shares one pan.
pub(crate) fn pan_segment(t: &Track, pos: Samples, start: usize, frames: usize, suspended: bool, surround: bool) -> (Samples, usize) {
    let stereo =
        !suspended && t.mixer.automation_mode.reads() && t.automation.iter().any(|l| matches!(l.param, AutoParam::Pan(_)) && !l.points.is_empty());
    if !stereo && !surround {
        return (pos, frames);
    }
    let here = pos.saturating_add(start as i64);
    let at = here.div_euclid(PAN_STEP).saturating_mul(PAN_STEP);
    let left = usize::try_from(at.saturating_add(PAN_STEP).saturating_sub(here)).unwrap_or(1).max(1);
    (at, start.saturating_add(left).min(frames))
}

pub(crate) fn send_level(t: &Track, i: usize, base: f32, pos: Samples, edit: &EditState) -> f32 {
    let lane = t
        .mixer
        .automation_mode
        .reads()
        .then(|| t.lane(&AutoParam::SendLevel(u8::try_from(i).unwrap_or(0))))
        .flatten()
        .filter(|lane| !lane.points.is_empty() && automation_lane_enabled(edit, Read, t.id, &lane.param));
    let trim =
        soundcraft_model::send_trim_lane(t, i).filter(|lane| !lane.points.is_empty() && automation_lane_enabled(edit, Read, t.id, &lane.param));
    if lane.is_none() && trim.is_none() {
        return base;
    }
    let db = lane.map_or(base, |lane| lane.value_at(pos, base)) + trim.map_or(0.0, |trim| trim.value_at(pos, 0.0));
    db.clamp(soundcraft_dsp::MIN_DB, crate::SEND_LEVEL_MAX_DB)
}
