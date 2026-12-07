use super::clip_filters::{CLIP_EQ_BYPASS, ClipInputCut, CutState};
use super::{Bound, Clip, ClipContent, Plugin, Range, Samples, Session, TrackId, db_to_gain, itu_stereo_fold};
use soundcraft_model::{ClipId, clip_gain};

const EQ_PREFIX: &str = "eq.";
pub const CLIP_DYNAMICS_MODE: &str = "dynamics.mode";
pub const CLIP_FX_INPUT_TRIM: &str = "input_trim";
pub const CLIP_FX_INPUT_INVERT: &str = "input_invert";

pub const CLIP_FX_STAGE_ORDER: &str = "stage_order";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipEffectStage {
    Eq,
    Dynamics,
    OutputGain,
}

impl ClipEffectStage {
    pub fn id(self) -> &'static str {
        match self {
            Self::Eq => "eq",
            Self::Dynamics => "dynamics",
            Self::OutputGain => "output_gain",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Eq => "EQ",
            Self::Dynamics => "Dynamics",
            Self::OutputGain => "Output Gain",
        }
    }
}

/// The order of the three modules after the input trim and filters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClipEffectOrder([ClipEffectStage; 3]);

impl Default for ClipEffectOrder {
    fn default() -> Self {
        Self::ALL[0]
    }
}

impl ClipEffectOrder {
    pub const ALL: [Self; 6] = {
        use ClipEffectStage::{Dynamics, Eq, OutputGain};
        [
            Self([Eq, Dynamics, OutputGain]),
            Self([Eq, OutputGain, Dynamics]),
            Self([Dynamics, Eq, OutputGain]),
            Self([Dynamics, OutputGain, Eq]),
            Self([OutputGain, Eq, Dynamics]),
            Self([OutputGain, Dynamics, Eq]),
        ]
    };

    pub fn from_ids(ids: [&str; 3]) -> Option<Self> {
        Self::ALL.into_iter().find(|order| order.stages().map(ClipEffectStage::id) == ids)
    }

    pub fn stages(self) -> [ClipEffectStage; 3] {
        self.0
    }

    pub fn stored(self) -> f64 {
        Self::ALL.iter().position(|order| *order == self).unwrap_or_default() as f64
    }

    pub fn of(session: &Session, clip: ClipId) -> Self {
        configured_clip_fx_params(session, clip.0).map_or_else(Self::default, Self::from_params)
    }

    fn from_params<'a>(mut params: impl Iterator<Item = (&'a str, f32)>) -> Self {
        let index = params.find(|(id, _)| *id == CLIP_FX_STAGE_ORDER).map(|(_, value)| value);
        Self::ALL.into_iter().enumerate().find_map(|(i, order)| (index == Some(i as f32)).then_some(order)).unwrap_or_default()
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum ClipDynamics {
    #[default]
    Compressor,
    Gate,
}

impl ClipDynamics {
    pub fn parse(mode: &str) -> Option<Self> {
        match mode {
            "compressor" => Some(Self::Compressor),
            "gate" => Some(Self::Gate),
            _ => None,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Compressor => "compressor",
            Self::Gate => "gate",
        }
    }

    pub fn plugin(self) -> &'static str {
        match self {
            Self::Compressor => "compressor",
            Self::Gate => "expander_gate",
        }
    }

    pub fn prefix(self) -> &'static str {
        match self {
            Self::Compressor => "comp.",
            Self::Gate => "gate.",
        }
    }

    pub fn stored(self) -> f64 {
        match self {
            Self::Compressor => 0.0,
            Self::Gate => 1.0,
        }
    }

    pub fn of(session: &Session, clip: ClipId) -> Self {
        configured_clip_fx_params(session, clip.0).and_then(clip_dynamics_mode).unwrap_or_default()
    }
}

fn clip_dynamics_mode<'a>(mut params: impl Iterator<Item = (&'a str, f32)>) -> Option<ClipDynamics> {
    let (_, value) = params.find(|(key, _)| *key == CLIP_DYNAMICS_MODE)?;
    match value {
        0.0 => Some(ClipDynamics::Compressor),
        1.0 => Some(ClipDynamics::Gate),
        _ => None,
    }
}

/// The configured processing sections and bypass state for an audio clip.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ClipEffectsStatus {
    pub input_inverted: bool,
    pub input_trim: bool,
    pub input_cuts: bool,
    pub eq_bypassed: bool,
    pub eq: bool,
    pub dynamics: bool,
    pub gain: bool,
    pub bypassed: bool,
}

/// Read the same clip effect configuration used for playback and offline rendering.
pub fn clip_effects_status(s: &Session, clip: ClipId) -> ClipEffectsStatus {
    let mut status = ClipEffectsStatus { bypassed: clip_fx_bypassed(s, clip.0), ..Default::default() };
    if let Some(params) = configured_clip_fx_params(s, clip.0) {
        let mode = clip_dynamics_mode(params.clone());
        let prefix = mode.unwrap_or_default().prefix();
        status.dynamics = mode.is_some();
        for (key, value) in params {
            status.input_inverted |= key == CLIP_FX_INPUT_INVERT && value == 1.0;
            status.input_trim |= key == CLIP_FX_INPUT_TRIM;
            status.input_cuts |= value == 1.0 && (key == ClipInputCut::Low.enabled_key() || key == ClipInputCut::High.enabled_key());
            status.eq_bypassed |= key == CLIP_EQ_BYPASS && value == 1.0;
            status.eq |= key.starts_with(EQ_PREFIX);
            status.dynamics |= key.starts_with(prefix);
            status.gain |= key == "gain";
        }
    }
    status
}

/// Input trim, input cuts, EQ, dynamics and output gain from the clip's stored settings.
pub(crate) struct ClipFx {
    eq: Option<Box<dyn Plugin>>,
    low_cut: CutState,
    high_cut: CutState,
    eq_bypassed: bool,
    dynamics: Option<(ClipDynamics, Box<dyn Plugin>)>,
    input_trim_db: f32,
    input_inverted: bool,
    gain_db: f32,
    stage_order: ClipEffectOrder,
    sr: f32,
    ch: usize,
}

/// Clip-effect parameters of a clip, or None when it has none or they are bypassed.
pub(crate) fn clip_fx_params(s: &Session, clip: u64) -> Option<impl Iterator<Item = (&str, f32)> + Clone> {
    if s.edit.values.is_empty() || clip_fx_bypassed(s, clip) {
        return None;
    }
    configured_clip_fx_params(s, clip)
}

fn clip_fx_bypassed(s: &Session, clip: u64) -> bool {
    Key::new(format_args!("clip_fx.bypass.{clip}")).is_none_or(|k| s.edit.flag(k.as_str()))
}

pub(crate) fn configured_clip_fx_params(s: &Session, clip: u64) -> Option<impl Iterator<Item = (&str, f32)> + Clone> {
    let pre = Key::new(format_args!("clip_fx.{clip}."))?;
    let mut params = s
        .edit
        .values
        .range::<str, _>((Bound::Included(pre.as_str()), Bound::Unbounded))
        .take_while(move |(k, _)| k.starts_with(pre.as_str()))
        .map(move |(k, v)| (k.get(pre.len..).unwrap_or(""), *v as f32))
        .peekable();
    params.peek()?;
    Some(params)
}

/// A short key formatted on the stack: lookups made on the audio thread must not allocate.
#[derive(Clone, Copy)]
pub(crate) struct Key {
    buf: [u8; 64],
    len: usize,
}

impl Key {
    /// None when the key doesn't fit.
    pub(crate) fn new(args: std::fmt::Arguments<'_>) -> Option<Key> {
        let mut k = Key { buf: [0; 64], len: 0 };
        std::fmt::Write::write_fmt(&mut k, args).ok()?;
        Some(k)
    }

    pub(crate) fn as_str(&self) -> &str {
        self.buf.get(..self.len).and_then(|b| std::str::from_utf8(b).ok()).unwrap_or("")
    }
}

impl std::fmt::Write for Key {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        let end = self.len.checked_add(s.len()).ok_or(std::fmt::Error)?;
        self.buf.get_mut(self.len..end).ok_or(std::fmt::Error)?.copy_from_slice(s.as_bytes());
        self.len = end;
        Ok(())
    }
}

impl ClipFx {
    pub(crate) fn new(sr: f32, ch: usize) -> ClipFx {
        ClipFx {
            eq: None,
            low_cut: CutState::default(),
            high_cut: CutState::default(),
            eq_bypassed: false,
            dynamics: None,
            input_trim_db: 0.0,
            input_inverted: false,
            gain_db: 0.0,
            stage_order: ClipEffectOrder::default(),
            sr,
            ch,
        }
    }
    /// Clear filter, detector and lookahead history (transport stop / locate).
    pub(crate) fn reset(&mut self) {
        self.reset_cuts();
        for plugin in self.eq.iter_mut().chain(self.dynamics.iter_mut().map(|(_, plugin)| plugin)) {
            plugin.reset();
        }
    }
    pub(crate) fn reset_cuts(&mut self) {
        self.low_cut.reset();
        self.high_cut.reset();
    }

    fn make(&self, id: &str) -> Option<Box<dyn Plugin>> {
        soundcraft_dsp::create(id).map(|mut p| {
            p.prepare(self.sr, 16_384, self.ch.max(1));
            p
        })
    }
    /// Legacy modules exist only when a parameter is set. A selected dynamics mode is explicit.
    pub(crate) fn configure<'a>(&mut self, params: impl Iterator<Item = (&'a str, f32)> + Clone) {
        let stage_order = ClipEffectOrder::from_params(params.clone());
        if self.stage_order != stage_order {
            self.stage_order = stage_order;
            self.reset();
        }
        self.input_trim_db = 0.0;
        self.input_inverted = false;
        self.gain_db = 0.0;
        self.configure_input_filters(params.clone());
        let has_eq = params.clone().any(|(k, _)| k.starts_with(EQ_PREFIX));
        let mode = clip_dynamics_mode(params.clone());
        let selected = mode.unwrap_or_default();
        let prefix = selected.prefix();
        let dynamics = (mode.is_some() || params.clone().any(|(k, _)| k.starts_with(prefix))).then_some(selected);
        if has_eq && self.eq.is_none() {
            self.eq = self.make("eq_7band");
        } else if !has_eq {
            self.eq = None;
        }
        if dynamics != self.dynamics.as_ref().map(|(mode, _)| *mode) {
            self.dynamics = dynamics.and_then(|mode| self.make(mode.plugin()).map(|plugin| (mode, plugin)));
        }
        for (k, v) in params {
            if let Some(p) = k.strip_prefix(EQ_PREFIX) {
                if let Some(eq) = &mut self.eq
                    && eq.param(p) != Some(v)
                {
                    eq.set_param(p, v);
                }
            } else if let Some(p) = k.strip_prefix(prefix) {
                if let Some((_, c)) = &mut self.dynamics
                    && c.param(p) != Some(v)
                {
                    c.set_param(p, v);
                }
            } else if k == CLIP_FX_INPUT_INVERT {
                self.input_inverted = v == 1.0;
            } else if k == CLIP_FX_INPUT_TRIM {
                self.input_trim_db = clamp_clip_fx_gain(v);
            } else if k == "gain" {
                self.gain_db = clamp_clip_fx_gain(v);
            }
        }
    }
    fn configure_input_filters<'a>(&mut self, params: impl Iterator<Item = (&'a str, f32)>) {
        let low = ClipInputCut::Low;
        let high = ClipInputCut::High;
        let mut low_settings = (false, low.default_hz());
        let mut high_settings = (false, high.default_hz());
        let mut eq_bypassed = false;
        for (key, value) in params {
            if key.starts_with("filter.") {
                low.read_param(&mut low_settings, key, value);
                high.read_param(&mut high_settings, key, value);
            }
            eq_bypassed |= key == CLIP_EQ_BYPASS && value == 1.0;
        }
        self.low_cut.configure(low, low_settings, self.ch, self.sr);
        self.high_cut.configure(high, high_settings, self.ch, self.sr);
        if self.eq_bypassed != eq_bypassed {
            self.eq_bypassed = eq_bypassed;
            if let Some(eq) = &mut self.eq {
                eq.reset();
            }
        }
    }

    /// Whether a configured module needs time to settle.
    pub(crate) fn has_smoothed_modules(&self) -> bool {
        (!self.eq_bypassed && self.eq.is_some()) || self.dynamics.is_some()
    }
    pub(crate) fn process(&mut self, io: &mut [Vec<f32>], frames: usize) {
        apply_clip_fx_gain(io, frames, self.input_trim_db, self.input_inverted);
        self.low_cut.process(io, frames);
        self.high_cut.process(io, frames);
        for stage in self.stage_order.stages() {
            match stage {
                ClipEffectStage::Eq if !self.eq_bypassed => {
                    if let Some(eq) = &mut self.eq {
                        eq.process(io, frames);
                    }
                }
                ClipEffectStage::Dynamics => {
                    if let Some((_, dynamics)) = &mut self.dynamics {
                        dynamics.process(io, frames);
                    }
                }
                ClipEffectStage::OutputGain => apply_clip_fx_gain(io, frames, self.gain_db, false),
                ClipEffectStage::Eq => {}
            }
        }
    }
}

fn clamp_clip_fx_gain(db: f32) -> f32 {
    if db.is_nan() { 0.0 } else { db.clamp(soundcraft_dsp::MIN_DB, crate::CLIP_FX_MAX_GAIN_DB) }
}

fn apply_clip_fx_gain(io: &mut [Vec<f32>], frames: usize, db: f32, inverted: bool) {
    if inverted || db.abs() > 1e-6 {
        let gain = db_to_gain(db) * if inverted { -1.0 } else { 1.0 };
        for channel in io {
            channel.iter_mut().take(frames).for_each(|sample| *sample *= gain);
        }
    }
}

fn clip_stretch(clip: &Clip) -> f64 {
    if clip.stretch.is_finite() && clip.stretch > 0.0 { clip.stretch } else { 1.0 }
}

fn source_sample(src: &[f32], offset: Samples, rel: Samples, stretch: f64) -> f32 {
    if (stretch - 1.0).abs() < 1e-9 {
        usize::try_from(offset.saturating_add(rel)).ok().and_then(|x| src.get(x)).copied().unwrap_or(0.0)
    } else {
        let f = offset as f64 + rel as f64 / stretch;
        let x0 = f.floor();
        let sample = |x: f64| if x >= 0.0 { src.get(x as usize).copied().unwrap_or(0.0) } else { 0.0 };
        let a = sample(x0);
        a + (sample(x0 + 1.0) - a) * (f - x0) as f32
    }
}

/// Materialize one source channel through the same sample mapping used by clip playback.
/// The caller bounds the offline render and applies clip fades and effects separately.
pub fn render_clip_source_channel(src: &[f32], clip: &Clip, offset: Samples) -> Vec<f32> {
    render_clip_source_span(src, clip, offset, 0..clip.length).collect()
}

/// Read a span of source audio in clip-relative playback frames, without clip gain or fades.
pub fn render_clip_source_span<'a>(src: &'a [f32], clip: &Clip, offset: Samples, span: std::ops::Range<Samples>) -> impl Iterator<Item = f32> + 'a {
    let stretch = clip_stretch(clip);
    span.map(move |frame| source_sample(src, offset, frame, stretch))
}

/// Render a directional span of one track's clip audio into stereo audition frames. A span is
/// half-open on the timeline in either direction, so consecutive sweeps share no boundary sample.
/// A long span can be traversed in a shorter preview buffer without reversing its order.
pub fn render_scrub_span(s: &Session, track: TrackId, from: Samples, to: Samples, out: &mut [[f32; 2]]) {
    render_scrub(s, track, None, from, to, out);
}

/// Audition only the clip being trimmed. The caller supplies a span bounded to its source
/// handles. Material just outside the current clip is read through its original source offset.
pub fn render_clip_scrub_span(s: &Session, track: TrackId, clip: &Clip, from: Samples, to: Samples, out: &mut [[f32; 2]]) {
    let mut preview = clip.clone();
    if from.min(to) < preview.start {
        preview.trim_start_to(from.min(to));
    }
    if from.max(to) > preview.end() {
        preview.trim_end_to(from.max(to));
    }
    render_scrub(s, track, Some(&preview), from, to, out);
}

fn render_scrub(s: &Session, track: TrackId, only: Option<&Clip>, from: Samples, to: Samples, out: &mut [[f32; 2]]) {
    out.fill([0.0; 2]);
    let range = Range::new(from.max(0), to.max(0));
    let Some(t) = s.track(track).filter(|t| !t.inactive) else { return };
    if range.is_empty() || out.is_empty() {
        return;
    }
    let forward = from < to;
    let distance = i128::from(range.len());
    let frames = out.len() as i128;
    let index = |samples: Samples| ((i128::from(samples) * frames + distance - 1) / distance) as usize;
    let channels = t.channels();
    let fade_length = s.sample_rate.samples(automatic_clip_fade_ms(s) / 1_000.0);
    let speakers = t.format.speakers();
    let clips = only.map_or(t.clips(), std::slice::from_ref);
    for clip in clips.iter().filter(|clip| !clip.muted) {
        let ClipContent::Audio { source, offset } = clip.content else { continue };
        let Some(hit) = clip.range().intersect(&range) else { continue };
        let Some(audio) = s.pool.get(source).filter(|audio| !audio.buffer.channels.is_empty()) else { continue };
        let (first, last) = if forward { (hit.start - range.start, hit.end - range.start) } else { (range.end - hit.end, range.end - hit.start) };
        let first = index(first);
        let stretch = clip_stretch(clip);
        let mut elastic = soundcraft_model::elastic_playback::PlaybackPlan::for_clip(s, clip).map(|plan| plan.reader());
        let bypassed = clip_gain::bypassed(&s.edit, clip.id);
        let (fade_in, fade_out) = automatic_fades(clip, t.clips(), fade_length);
        let offsets = (clip_gain::fade_offset(&s.edit, clip, true), clip_gain::fade_offset(&s.edit, clip, false));
        let links = soundcraft_model::fade_link::LinkedFades::new(s, clip);
        let position = |i: usize| {
            let delta = (i as i128 * distance / frames) as Samples;
            if forward { range.start + delta } else { range.end - 1 - delta }
        };
        let Some(target) = out.get_mut(first..index(last)) else { continue };
        const GAIN_BLOCK: usize = 128;
        let mut work = [0.0; GAIN_BLOCK];
        for (block, target) in target.chunks_mut(GAIN_BLOCK).enumerate() {
            let offset_at = |i| position(first + block * GAIN_BLOCK + i);
            let gains = &mut work[..target.len()];
            for (i, gain) in gains.iter_mut().enumerate() {
                *gain = links.gain(clip, offset_at(i) - clip.start, (fade_in, fade_out), offsets, bypassed);
            }
            apply_group_gain(s, clip, gains, offset_at);
            let mut frames = [None; GAIN_BLOCK];
            if let Some(reader) = elastic.as_mut() {
                for (i, frame) in frames.iter_mut().take(gains.len()).enumerate() {
                    *frame = reader.frame(offset_at(i) - clip.start);
                }
            }
            for (c, source) in audio.buffer.channels.iter().cycle().take(channels).enumerate() {
                let (left, right) = match channels {
                    1 => (1.0, 1.0),
                    2 if c == 0 => (1.0, 0.0),
                    2 => (0.0, 1.0),
                    _ => speakers.get(c).copied().map(itu_stereo_fold).unwrap_or((0.0, 0.0)),
                };
                if left == 0.0 && right == 0.0 {
                    continue;
                }
                for (i, (frame, gain)) in target.iter_mut().zip(gains.iter()).enumerate() {
                    let sample = frames[i]
                        .map_or_else(|| source_sample(source, offset, offset_at(i) - clip.start, stretch), |frame| frame.read(source))
                        * gain;
                    if sample.is_finite() {
                        frame[0] += sample * left;
                        frame[1] += sample * right;
                    }
                }
            }
        }
    }
}

pub const AUTO_CLIP_FADE_KEY: &str = "clip.auto_fade_ms";
pub const MAX_AUTO_CLIP_FADE_MS: f64 = 1_000.0;

/// The session's non-destructive boundary ramp. Missing settings leave legacy sessions unchanged.
pub fn automatic_clip_fade_ms(s: &Session) -> f64 {
    s.edit.values.get(AUTO_CLIP_FADE_KEY).copied().filter(|value| value.is_finite()).unwrap_or(0.0).clamp(0.0, MAX_AUTO_CLIP_FADE_MS)
}

pub(crate) fn automatic_fades(clip: &Clip, lane: &[Clip], frames: Samples) -> (soundcraft_model::Fade, soundcraft_model::Fade) {
    use soundcraft_model::{Fade, FadeShape};

    if frames <= 0 || clip.fade_in.len > 0 && clip.fade_out.len > 0 {
        return (clip.fade_in, clip.fade_out);
    }
    let overlapping =
        |edge| lane.iter().any(|other| other.id != clip.id && other.is_audio() && !other.muted && other.start < edge && edge < other.end());
    let front = clip.fade_in.len == 0 && !overlapping(clip.start);
    let back = clip.fade_out.len == 0 && !overlapping(clip.end());
    let room = |opposing| clip.length.saturating_sub(opposing).max(0);
    let input = if front { frames.min(if back { clip.length / 2 } else { room(clip.fade_out.len) }) } else { clip.fade_in.len };
    let output = if back { frames.min(room(input)) } else { clip.fade_out.len };
    let fade = |len| Fade { len, shape: FadeShape::Linear, curvature: 0.0 };
    (if front { fade(input) } else { clip.fade_in }, if back { fade(output) } else { clip.fade_out })
}

pub(crate) fn render_clip(s: &Session, clip: &Clip, pos: Samples, frames: usize, buf: &mut [Vec<f32>], _scratch: &mut [f32]) {
    render_clip_with_fades(s, clip, pos, frames, buf, (clip.fade_in, clip.fade_out));
}

pub(crate) fn render_clip_with_fades(
    s: &Session,
    clip: &Clip,
    pos: Samples,
    frames: usize,
    buf: &mut [Vec<f32>],
    (fade_in, fade_out): (soundcraft_model::Fade, soundcraft_model::Fade),
) {
    let ClipContent::Audio { source, offset } = clip.content else { return };
    let block = Range { start: pos, end: pos.saturating_add(frames as i64) };
    let Some(isect) = clip.range().intersect(&block) else { return };
    let Some(audio) = s.pool.get(source) else { return };
    let nsrc = audio.buffer.channels.len();
    if nsrc == 0 {
        return;
    }
    let stretch = clip_stretch(clip);
    let repairs = soundcraft_model::clip_repair::repairs(&s.edit, clip.id);
    let mut elastic = soundcraft_model::elastic_playback::PlaybackPlan::for_clip(s, clip).map(|plan| plan.reader());
    let i0 = usize::try_from(isect.start - pos).unwrap_or(0);
    let i1 = usize::try_from(isect.end - pos).unwrap_or(0).min(frames);
    let bypassed = clip_gain::bypassed(&s.edit, clip.id);
    let offsets = (clip_gain::fade_offset(&s.edit, clip, true), clip_gain::fade_offset(&s.edit, clip, false));
    let links = soundcraft_model::fade_link::LinkedFades::new(s, clip);
    let relative = |index| pos.saturating_add(index as Samples).saturating_sub(clip.start);
    let varying = (!bypassed && !clip.gain_env.is_empty()) || relative(i0) < fade_in.len || relative(i1) > clip.length.saturating_sub(fade_out.len);
    // Evaluate at the actual sample so range edits and nonlinear fades don't depend on how a
    // caller partitions its render blocks. Calculate the shared gain only once for all channels.
    const GAIN_BLOCK: usize = 128;
    let mut gains = [0.0; GAIN_BLOCK];
    let fixed = links.gain(clip, relative(i0), (fade_in, fade_out), offsets, bypassed);
    for start in (i0..i1).step_by(GAIN_BLOCK) {
        let gains = &mut gains[..(i1 - start).min(GAIN_BLOCK)];
        if varying {
            for (i, gain) in gains.iter_mut().enumerate() {
                *gain = links.gain(clip, relative(start + i), (fade_in, fade_out), offsets, bypassed);
            }
        } else {
            gains.fill(fixed);
        }
        apply_group_gain(s, clip, gains, |i| pos.saturating_add((start + i) as Samples));
        let mut frames = [None; GAIN_BLOCK];
        if let Some(reader) = elastic.as_mut() {
            for (i, frame) in frames.iter_mut().take(gains.len()).enumerate() {
                *frame = reader.frame(relative(start + i));
            }
        }
        for (ch, dst) in buf.iter_mut().enumerate() {
            let src = audio.buffer.channels.get(ch % nsrc).map(Vec::as_slice).unwrap_or(&[]);
            let Some(dst) = dst.get_mut(start..) else { continue };
            for (i, (sample, gain)) in dst.iter_mut().zip(gains.iter()).enumerate() {
                let source_index = offset.saturating_add(relative(start + i));
                let mut value = frames[i].map_or_else(|| source_sample(src, offset, relative(start + i), stretch), |frame| frame.read(src));
                if elastic.is_none()
                    && let Some(repair) = repairs.iter().find(|repair| repair.channel == ch % nsrc && repair.sample == source_index)
                {
                    value = repair.value;
                }
                *sample += value * gain;
            }
        }
    }
}

fn apply_group_gain(s: &Session, clip: &Clip, gains: &mut [f32], at: impl Fn(usize) -> Samples) {
    for curve in soundcraft_model::clip_group::fades(s, clip.group) {
        for (i, gain) in gains.iter_mut().enumerate() {
            *gain *= curve.gain(at(i));
        }
    }
    for envelope in soundcraft_model::clip_group::gains(s, clip.group) {
        for (i, gain) in gains.iter_mut().enumerate() {
            *gain *= envelope.gain(at(i));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_effects_status_reports_configured_sections_under_bypass() {
        let mut s = Session::default();
        let id = ClipId(12);
        s.edit.values.insert("clip_fx.12.eq.low_shelf_gain".into(), 6.0);
        s.edit.values.insert("clip_fx.12.comp.threshold".into(), -20.0);
        s.edit.values.insert("clip_fx.120.gain".into(), 8.0);
        let expected = ClipEffectsStatus { eq: true, dynamics: true, ..Default::default() };
        assert_eq!(clip_effects_status(&s, id), expected);
        assert_eq!(clip_fx_params(&s, id.0).map(Iterator::count), Some(2));

        s.edit.set_flag("clip_fx.bypass.12", true);
        assert_eq!(clip_effects_status(&s, id), ClipEffectsStatus { bypassed: true, ..expected });
        assert!(clip_fx_params(&s, id.0).is_none());
    }

    #[test]
    fn a_clip_repair_replaces_only_its_sample_in_the_rendered_audio() {
        use craft_audio::AudioBuffer;
        use soundcraft_model::{ChannelFormat, SourceAudio, SourceId, TrackKind};
        use std::sync::Arc;

        let mut s = Session::default();
        let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Take"));
        let source = SourceId(900);
        let mut pcm = vec![0.0; 4_800];
        pcm[2_400] = 1.0;
        s.pool.insert(source, Arc::new(SourceAudio::new(AudioBuffer { sample_rate: 48_000, channels: vec![pcm] })));
        let clip = Clip::audio(s.new_clip_id(), "Take", source, 0, 0, 4_800);
        let id = clip.id;
        s.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(clip);
        let before = crate::render_range(&s, Range::new(0, 4_800), 512);
        assert!(before[0][2_400].abs() > 0.1, "before: {}", before[0][2_400]);
        soundcraft_model::clip_repair::set(&mut s.edit, id, soundcraft_model::clip_repair::Repair { channel: 0, sample: 2_400, value: 0.25 });
        let after = crate::render_range(&s, Range::new(0, 4_800), 512);
        assert!(
            after[0][2_400].abs() < before[0][2_400].abs() * 0.5,
            "the repair replaces the isolated spike: {} -> {}",
            before[0][2_400],
            after[0][2_400]
        );
        assert!(
            (after[0][2_399] - before[0][2_399]).abs() < 1e-6 && (after[0][2_401] - before[0][2_401]).abs() < 1e-6,
            "neighbouring samples stay unchanged"
        );
        assert_eq!(s.pool.get(source).unwrap().buffer.channels[0][2_400], 1.0, "the source audio is non-destructive");
    }
}
