use super::clips::{ClipFx, clip_fx_params, render_clip};
use super::pan::itu_stereo_fold;
use super::{AutoParam, BusId, ChannelFormat, MixEngine, Range, Route, Samples, Session, TrackId, main_channels};

/// Ceiling on one in-memory offline render (samples summed over channels): 2^29 f32 = 2 GiB, about
/// 93 minutes of stereo at 48 kHz. Longer requests are truncated rather than exhausting memory;
/// [`RangeRender`] streams any length.
pub const MAX_RENDER_SAMPLES: usize = 1 << 29;

/// Offline render of the main mix over `range` (planar, [`main_channels`] channels in SMPTE/WAV
/// order). The mix's delay-compensation latency is removed, so the result lines up with the
/// timeline.
pub fn render_range(s: &Session, range: Range, block: usize) -> Vec<Vec<f32>> {
    render_in_memory(s, None, range, block)
}

/// Offline render of one bus over `range` (planar, the bus format's channel count).
/// The compensation delay written onto the bus is removed (track inserts, and the aux returns
/// when an aux returns onto it), so the bus lines up with the timeline. An unknown bus is silent.
pub fn render_bus(s: &Session, bus: BusId, range: Range, block: usize) -> Vec<Vec<f32>> {
    render_in_memory(s, Some(bus), range, block)
}

fn render_in_memory(s: &Session, bus: Option<BusId>, range: Range, block: usize) -> Vec<Vec<f32>> {
    let nch = source_channels(s, bus);
    let len = usize::try_from(range.len().max(0)).unwrap_or(0).min(MAX_RENDER_SAMPLES / nch.max(1));
    let mut out: Vec<Vec<f32>> = (0..nch).map(|_| Vec::with_capacity(len)).collect();
    let mut render = RangeRender::new(s, bus, Range::new(range.start, range.start + len as i64), block);
    while let Some((chunk, n)) = render.next_block(s) {
        for (o, c) in out.iter_mut().zip(chunk) {
            o.extend_from_slice(c.get(..n).unwrap_or_default());
        }
    }
    out
}

/// Channels of the main mix, or of `bus` (none for an unknown bus).
pub fn source_channels(s: &Session, bus: Option<BusId>) -> usize {
    match bus {
        Some(id) => s.bus(id).map_or(0, |b| b.format.channels()),
        None => main_channels(s),
    }
}

/// How many times [`RangeRender`] renders its first block again while a plugin's latency changes.
const FIRST_BLOCK_TRIES: usize = 4;

/// [`render_range`] or [`render_bus`] of any length, a block at a time.
pub struct RangeRender {
    eng: MixEngine,
    bus: Option<BusId>,
    strip: Option<TrackId>,
    tmp: Vec<Vec<f32>>,
    start: Samples,
    done: usize,
    total: usize,
    latency: usize,
}

impl RangeRender {
    /// Renders the main mix over `range`, or `bus` when one is named.
    pub fn new(s: &Session, bus: Option<BusId>, range: Range, block: usize) -> Self {
        Self::with_mode(s, bus, range, block, true)
    }

    /// Fresh playback-mode graph for a clocked bounce, without using the audio-device callbacks.
    pub fn new_realtime(s: &Session, bus: Option<BusId>, range: Range, block: usize) -> Self {
        Self::with_mode(s, bus, range, block, false)
    }

    fn with_mode(s: &Session, bus: Option<BusId>, range: Range, block: usize, offline: bool) -> Self {
        let nch = source_channels(s, bus);
        let mut eng = MixEngine::new(s.sample_rate.as_f64() as f32, block);
        eng.set_offline(offline);
        let tmp = vec![vec![0.0f32; eng.max_block()]; nch];
        let len = if nch == 0 { 0 } else { usize::try_from(range.len().max(0)).unwrap_or(0) };
        RangeRender { eng, bus, strip: None, tmp, start: range.start, done: 0, total: len, latency: 0 }
    }

    fn for_strip(s: &Session, track: TrackId, range: Range) -> Option<Self> {
        let t = s.track(track)?;
        let nch = super::insert_processing_width(t, main_channels(s), usize::MAX);
        let mut render = Self::new(s, None, range, 1024);
        render.strip = Some(track);
        render.tmp.resize_with(nch, || vec![0.0; render.eng.max_block()]);
        Some(render)
    }

    /// Graph frames consumed, including delay compensation not yet delivered to the file.
    pub fn processed_frames(&self) -> usize {
        self.done
    }

    /// The engine, for tests that hand it fake hosted plugins.
    #[cfg(test)]
    pub(crate) fn engine(&mut self) -> &mut MixEngine {
        &mut self.eng
    }

    fn render(&mut self, s: &Session, pos: Samples, n: usize) {
        if let Some(track) = self.strip {
            self.eng.render(s, pos, n, &mut []);
            if let Some(strip) = self.eng.strips.get(&track) {
                for (out, input) in self.tmp.iter_mut().zip(&strip.buf) {
                    out[..n].copy_from_slice(&input[..n]);
                }
            }
            return;
        }
        match self.bus {
            Some(id) => {
                self.eng.render(s, pos, n, &mut []);
                self.eng.copy_bus(id, n, &mut self.tmp);
            }
            None => self.eng.render(s, pos, n, &mut self.tmp),
        }
    }

    /// Renders one more block of the mix of `s` (the session given to [`RangeRender::new`]) and
    /// returns it as `(channels, n)`: the next `n` samples of the range lead each channel (none
    /// while the mix's latency is still being skipped). `None` once the range is done.
    pub fn next_block(&mut self, s: &Session) -> Option<(&[Vec<f32>], usize)> {
        if self.done >= self.total {
            return None;
        }
        let n = (self.total - self.done).min(self.eng.max_block());
        self.render(s, self.start + self.done as i64, n);
        // Hosted plugins may only find their latency once they process, and apply it when they
        // are restarted. If one did on the first block, start over from a clean state, so that
        // block and the latency trimmed off it line up too. The head trim is the first block's:
        // a later change (an automated lookahead) moves the alignment from that block on, as in
        // playback, since the audio before it has already gone out.
        if self.eng.idle_plugins() && self.done == 0 {
            // A plugin may settle in more than one step: start over until none changes, a few
            // times at most.
            let mut settled = false;
            for _ in 0..FIRST_BLOCK_TRIES {
                self.eng.reset_and_reprepare();
                self.render(s, self.start, n);
                if !self.eng.idle_plugins() {
                    settled = true;
                    break;
                }
            }
            if !settled {
                log::warn!("a plugin's latency kept changing on the first block; the render may not line up with the timeline");
            }
        }
        if self.done == 0 {
            // The first block tells the mix's latency: render that much more and drop the head.
            self.latency = if let Some(id) = self.strip {
                let returns = if s.track(id).is_some_and(super::is_aux) { self.eng.aux_latency } else { 0 };
                self.eng.track_latency + returns
            } else {
                self.bus.map_or(self.eng.latency, |bus| self.eng.bus_latency(bus, s.edit.delay_compensation))
            };
            self.total = self.total.saturating_add(self.latency);
        }
        let skip = self.latency.saturating_sub(self.done).min(n);
        self.done += n;
        if skip > 0 && skip < n {
            for c in &mut self.tmp {
                c.copy_within(skip..n, 0);
            }
        }
        Some((&self.tmp, n - skip))
    }
}

/// ITU-R BS.775 stereo fold-down of planar audio in `fmt` (C and surrounds at -3 dB, LFE dropped;
/// Ambisonics play their W channel). Mono/stereo input is returned unchanged.
pub fn fold_down_stereo(fmt: ChannelFormat, ch: &[Vec<f32>]) -> Vec<Vec<f32>> {
    if ch.len() <= 2 {
        return ch.to_vec();
    }
    let len = ch.iter().map(Vec::len).max().unwrap_or(0);
    let mut out = vec![vec![0.0f32; len]; 2];
    let sp = fmt.speakers();
    let h = std::f32::consts::FRAC_1_SQRT_2;
    for (c, src) in ch.iter().enumerate() {
        let (gl, gr) = match sp.get(c) {
            Some(x) if sp.len() == ch.len() => itu_stereo_fold(*x),
            _ if c == 0 => (h, h),
            _ => (0.0, 0.0),
        };
        for (g, dst) in [(gl, 0usize), (gr, 1)] {
            if g == 0.0 {
                continue;
            }
            if let Some(d) = out.get_mut(dst) {
                for (o, x) in d.iter_mut().zip(src.iter()) {
                    *o += x * g;
                }
            }
        }
    }
    out
}

/// Block size for clip effects in [`render_clips`].
const CLIP_FX_BLOCK: usize = 4096;
/// Most a clip effect keeps rendering past its clip's end in [`render_clips`], in seconds.
const MAX_CLIP_FX_TAIL_SECONDS: f64 = 10.0;
/// Silent lead-in run before a clip with effects so smoothed parameters (EQ) settle, in seconds
/// (the smoothers settle within ~0.3 s).
const CLIP_FX_SETTLE_SECONDS: f64 = 1.0;
/// Frames an effect advances its smoothed parameters by at a time (the EQ's chunk). Processing starts on a
/// multiple of it from the selection's start, as a render of the whole selection would, so the smoothers
/// step at the same samples.
const CLIP_FX_CHUNK: usize = 32;
/// A tail block whose peak is below this (-180 dBFS) ends a clip effect's tail.
const CLIP_FX_TAIL_FLOOR: f32 = 1e-9;

/// Render only one track's clips (no mixer processing) — Consolidate.
pub fn render_clips(s: &Session, track: TrackId, range: Range) -> Vec<Vec<f32>> {
    render_clips_where(s, track, range, |_| true)
}

/// Render an individual audio clip with the same gain, fades and effects as the track's audio.
pub fn render_one_clip(s: &Session, track: TrackId, clip: soundcraft_model::ClipId, range: Range) -> Vec<Vec<f32>> {
    render_clips_where(s, track, range, |id| id == clip)
}

fn render_clips_where(s: &Session, track: TrackId, range: Range, matches: impl Fn(soundcraft_model::ClipId) -> bool) -> Vec<Vec<f32>> {
    let Some(t) = s.track(track) else { return Vec::new() };
    let len = usize::try_from(range.len().max(0)).unwrap_or(0).min(MAX_RENDER_SAMPLES / t.channels().max(1));
    let mut out = vec![vec![0.0f32; len]; t.channels().max(1)];
    let mut scratch = Vec::new();
    // One reusable block for every clip with effects.
    let mut block: Vec<Vec<f32>> = Vec::new();
    let max_tail = s.sample_rate.samples(MAX_CLIP_FX_TAIL_SECONDS).max(0);
    for c in t.clips().iter().filter(|c| matches(c.id) && !c.muted && c.range().overlaps(&range)) {
        match clip_fx_params(s, c.id.0) {
            None => render_clip(s, c, range.start, len, &mut out, &mut scratch),
            Some(params) => {
                if block.len() != out.len() {
                    block = vec![vec![0.0f32; CLIP_FX_BLOCK]; out.len()];
                }
                let mut fx = ClipFx::new(s.sample_rate.as_f64() as f32, out.len());
                fx.configure(params);
                // The effects start from silence, so nothing comes out before the clip starts:
                // process from there through the clip and a bounded tail, not the whole selection.
                let offset = |at: Samples| usize::try_from(at.saturating_sub(range.start).max(0)).unwrap_or(usize::MAX).min(len);
                let first = offset(c.start);
                let clip_end = offset(c.end());
                let tail_end = offset(c.end().saturating_add(max_tail));
                // Smoothed parameters start at their defaults; settle them on silence, as the
                // full-span render did, so the clip opens at the configured setting.
                // (the clip's own samples start inside the first chunk when `first` is not on the grid)
                let grid = first - first % CLIP_FX_CHUNK;
                let mut lead = grid.min(usize::try_from(s.sample_rate.samples(CLIP_FX_SETTLE_SECONDS).max(0)).unwrap_or(0));
                lead -= lead % CLIP_FX_CHUNK;
                // a gain-only effect has no smoother to settle
                if !fx.has_smoothed_modules() {
                    lead = 0;
                }
                while lead > 0 {
                    let n = lead.min(CLIP_FX_BLOCK);
                    for ch in &mut block {
                        ch.fill(0.0);
                    }
                    fx.process(&mut block, n);
                    lead -= n;
                }
                let mut done = grid;
                while done < len {
                    let n = (len - done).min(CLIP_FX_BLOCK);
                    for ch in &mut block {
                        ch.fill(0.0);
                    }
                    if done < clip_end {
                        render_clip(s, c, range.start.saturating_add(done as i64), n, &mut block, &mut scratch);
                    }
                    fx.process(&mut block, n);
                    let mut peak = 0.0f32;
                    for (o, b) in out.iter_mut().zip(block.iter()) {
                        if let Some(dst) = o.get_mut(done..done + n) {
                            for (x, y) in dst.iter_mut().zip(b.iter()) {
                                *x += *y;
                                peak = peak.max(y.abs());
                            }
                        }
                    }
                    done += n;
                    if done >= clip_end && (done >= tail_end || peak < CLIP_FX_TAIL_FLOOR) {
                        break;
                    }
                }
            }
        }
    }
    out
}

/// One offline graph pass captures all commit stems, so a plug-in's main and auxiliary
/// outputs originate in the same invocation even when the processor is nondeterministic.
pub fn render_aligned_commit_stems(session: &Session, stems: &[(TrackId, Option<BusId>, usize)], range: Range) -> Option<Vec<Vec<Vec<f32>>>> {
    let start = range.start.min(0);
    let selected = usize::try_from(range.start.checked_sub(start)?).ok()?;
    let length = usize::try_from(range.len()).ok()?;
    let channels = stems.iter().try_fold(0usize, |sum, (_, _, channels)| sum.checked_add(*channels))?;
    if length == 0 || channels == 0 || length > MAX_RENDER_SAMPLES / channels {
        return None;
    }
    let mut engine = MixEngine::new(session.sample_rate.as_f64() as f32, 1024);
    engine.set_offline(true);
    let mut output: Vec<Vec<Vec<f32>>> = stems.iter().map(|(_, _, channels)| (0..*channels).map(|_| Vec::with_capacity(length)).collect()).collect();
    let mut latency = Vec::with_capacity(stems.len());
    let mut stop = selected.checked_add(length)?;
    let mut done = 0;
    while done < stop {
        let block = (stop - done).min(engine.max_block());
        let position = start.checked_add(i64::try_from(done).ok()?)?;
        engine.render(session, position, block, &mut []);
        if engine.idle_plugins() && done == 0 {
            for _ in 0..FIRST_BLOCK_TRIES {
                engine.reset_and_reprepare();
                engine.render(session, position, block, &mut []);
                if !engine.idle_plugins() {
                    break;
                }
            }
        }
        if done == 0 {
            latency.extend(stems.iter().map(|(track, _, _)| {
                let return_delay = if session.track(*track).is_some_and(super::is_aux) { engine.aux_latency } else { 0 };
                engine.track_latency.saturating_add(return_delay)
            }));
            stop = stop.checked_add(latency.iter().copied().max().unwrap_or_default())?;
        }
        for (((track, bus, width), output), &delay) in stems.iter().zip(&mut output).zip(&latency) {
            let first = selected.checked_add(delay)?;
            let from = first.saturating_sub(done).min(block);
            let to = first.checked_add(length)?.saturating_sub(done).min(block);
            let audio = match bus {
                Some(bus) => engine.bus_audio(*bus)?,
                None => engine.strips.get(track)?.buf.as_slice(),
            };
            if *width == 1 && audio.len() == 2 {
                output[0].extend(audio[0][from..to].iter().zip(&audio[1][from..to]).map(|(left, right)| 0.5 * (left + right)));
            } else if *width == audio.len() {
                for (target, source) in output.iter_mut().zip(audio) {
                    target.extend_from_slice(&source[from..to]);
                }
            } else {
                return None;
            }
        }
        done += block;
    }
    if stems.iter().any(|(track, _, _)| !successful_track_capture(session, &engine, *track)) {
        return None;
    }
    Some(output)
}

/// Render one track through its inserts (pre-fader) — Commit / Freeze.
pub fn render_track_pre_fader(s: &Session, track: TrackId, range: Range) -> Vec<Vec<f32>> {
    let solo = track_render_session(s, track, None);
    fold_committed_mono(s, track, render_range(&solo, range, 1024))
}

/// Commit a selection after processing its preceding timeline context, keeping only the
/// selected frames in memory. Effects started before the selection can still ring into it.
pub fn render_track_selection(s: &Session, track: TrackId, range: Range) -> Option<Vec<Vec<f32>>> {
    render_track_selection_cancelable(s, track, range, || false)
}

/// Like selection rendering, but permits canceling between blocks during long prerolls.
pub fn render_track_selection_cancelable(s: &Session, track: TrackId, range: Range, canceled: impl Fn() -> bool) -> Option<Vec<Vec<f32>>> {
    if canceled() {
        return None;
    }
    let solo = track_render_session(s, track, None);
    let render = RangeRender::new(&solo, None, Range::new(range.start.min(0), range.end), 1024);
    Some(fold_committed_mono(s, track, collect_selection_cancelable(&solo, render, range, canceled)?))
}

fn collect_selection(s: &Session, render: RangeRender, range: Range) -> Option<Vec<Vec<f32>>> {
    collect_selection_cancelable(s, render, range, || false)
}

fn collect_selection_cancelable(s: &Session, mut render: RangeRender, range: Range, canceled: impl Fn() -> bool) -> Option<Vec<Vec<f32>>> {
    let start = usize::try_from(range.start.checked_sub(render.start)?).ok()?;
    let end = render.total;
    let channels = render.tmp.len();
    if start >= end || end > MAX_RENDER_SAMPLES / channels.max(1) {
        return None;
    }
    let mut out: Vec<Vec<f32>> = (0..channels).map(|_| Vec::with_capacity(end - start)).collect();
    let mut rendered = 0_usize;
    while !canceled() {
        let Some((block, frames)) = render.next_block(s) else { break };
        let first = start.saturating_sub(rendered).min(frames);
        for (out, channel) in out.iter_mut().zip(block) {
            out.extend_from_slice(&channel[first..frames]);
        }
        rendered += frames;
    }
    (rendered == end && !canceled() && successful_strip_capture(s, &render)).then_some(out)
}

/// Capture a full track render plus the tail allowed by the live instances' reports.
pub fn render_track_pre_fader_with_tail(s: &Session, track: TrackId, range: Range, minimum_tail: usize) -> Option<Vec<Vec<f32>>> {
    let solo = track_render_session(s, track, None);
    let mut out = vec![Vec::new(); source_channels(&solo, None)];
    let render = RangeRender::new(&solo, None, range, 1024);
    stream_track_and_tail(&solo, render, track, &[], minimum_tail, |audio, frames, _| {
        for (target, channel) in out.iter_mut().zip(audio) {
            target.extend_from_slice(channel.get(..frames).unwrap_or_default());
        }
    })?;
    Some(fold_committed_mono(s, track, out))
}

/// Measure how far the audible tail of just the source clips in `range` extends.
pub fn track_insert_tail_end(s: &Session, track: TrackId, range: Range, minimum_tail: usize, floor: f32) -> Option<Samples> {
    let solo = track_render_session(s, track, Some(range));
    let source_frames = usize::try_from(range.len()).ok()?;
    let mono = s.track(track).is_some_and(|t| t.channels() == 1);
    let floor = if mono { floor / std::f32::consts::SQRT_2 } else { floor };
    let mut end = range.end;
    let render = RangeRender::new(&solo, None, range, 1024);
    stream_track_and_tail(&solo, render, track, &[], minimum_tail, |audio, frames, elapsed| {
        let after_source = source_frames.saturating_sub(elapsed);
        let last = audio.iter().filter_map(|channel| channel.get(after_source..frames)?.iter().rposition(|sample| sample.abs() > floor)).max();
        if let Some(last) = last {
            end = range.start.saturating_add((elapsed + after_source + last + 1) as Samples);
        }
    })?;
    Some(end)
}

/// Render a selected time range through one insert, in the strip's native channel layout.
pub fn render_track_insert_prefix(s: &Session, track: TrackId, range: Range, through: usize) -> Option<Vec<Vec<f32>>> {
    let snapshot = strip_render_session(s, track, Some(through))?;
    let render = RangeRender::for_strip(&snapshot, track, Range::new(range.start.min(0), range.end))?;
    collect_selection(&snapshot, render, range)
}

/// Render the track input and insert prefix at native width, preserving the reported tail.
pub fn render_track_insert_prefix_with_tail(s: &Session, track: TrackId, feeds: &[TrackId], end: Samples, through: usize) -> Option<Vec<Vec<f32>>> {
    let snapshot = strip_render_session(s, track, Some(through))?;
    // Keep the usual offline automation block grid when extending into the insert tail.
    let block = 1024;
    let end = end.checked_add(block - 1)? / block * block;
    let render = RangeRender::for_strip(&snapshot, track, Range::new(0, end))?;
    let mut out = vec![Vec::new(); render.tmp.len()];
    let minimum_tail = usize::try_from(snapshot.sample_rate.samples(2.0)).ok()?;
    stream_track_and_tail(&snapshot, render, track, feeds, minimum_tail, |audio, frames, _| {
        for (target, channel) in out.iter_mut().zip(audio) {
            target.extend_from_slice(&channel[..frames]);
        }
    })?;
    Some(out)
}

/// Render a full insert chain. With an output layout, tap the panned post-fader signal;
/// otherwise use the native pre-fader strip so its controls can stay editable.
pub fn render_track_commit_controls(
    s: &Session,
    track: TrackId,
    range: Range,
    output: Option<ChannelFormat>,
    tail: Option<usize>,
) -> Option<Vec<Vec<f32>>> {
    let context = Range::new(range.start.min(0), range.end);
    let (snapshot, render) = if let Some(layout) = output {
        let mut snapshot = s.clone();
        let bus = snapshot.add_bus("Committed Output", layout);
        soundcraft_model::output_fanout::clear(&mut snapshot.edit, track);
        let t = snapshot.track_mut(track)?;
        t.mixer.output = Route::Bus(bus);
        t.mixer.sends.fill(None);
        t.mixer.solo_safe = true;
        snapshot.edit.set_flag(&soundcraft_model::inactive_output_flag(track), false);
        soundcraft_model::set_manual_delay(&mut snapshot.edit, track, 0, true);
        let render = RangeRender::new(&snapshot, Some(bus), context, 1024);
        (snapshot, render)
    } else {
        let snapshot = strip_render_session(s, track, None)?;
        let render = RangeRender::for_strip(&snapshot, track, context)?;
        (snapshot, render)
    };
    if let Some(tail) = tail {
        let mut out = vec![Vec::new(); render.tmp.len()];
        stream_track_and_tail(&snapshot, render, track, &[], tail, |audio, frames, _| {
            for (target, channel) in out.iter_mut().zip(audio) {
                target.extend_from_slice(&channel[..frames]);
            }
        })?;
        Some(out)
    } else {
        collect_selection(&snapshot, render, range)
    }
}

fn strip_render_session(s: &Session, track: TrackId, through: Option<usize>) -> Option<Session> {
    let mut snapshot = s.clone();
    let last_insert = through.unwrap_or(soundcraft_model::INSERT_SLOTS - 1);
    if through.is_some() {
        soundcraft_model::freeze::set_cache(&mut snapshot, track, None);
    }
    soundcraft_model::set_manual_delay(&mut snapshot.edit, track, 0, true);
    if soundcraft_model::console::post_insert_tracks(&snapshot.edit).any(|id| id == track) {
        soundcraft_model::console::set_track_bypass(&mut snapshot.edit, track, true);
    }
    let t = snapshot.track_mut(track)?;
    t.mixer.volume_db = 0.0;
    t.mixer.mute = false;
    t.mixer.solo_safe = true;
    t.mixer.vca = None;
    for insert in t.mixer.inserts.iter_mut().skip(last_insert + 1) {
        *insert = None;
    }
    t.automation.retain(|lane| matches!(lane.param, AutoParam::Plugin { slot, .. } if usize::from(slot) <= last_insert));

    Some(snapshot)
}

fn stream_track_and_tail(
    s: &Session,
    mut render: RangeRender,
    track: TrackId,
    feeds: &[TrackId],
    minimum_tail: usize,
    mut consume: impl FnMut(&[Vec<f32>], usize, usize),
) -> Option<()> {
    let len = render.total;
    let max = MAX_RENDER_SAMPLES / render.tmp.len().max(1);
    if len == 0 || len > max {
        return None;
    }
    let mut elapsed = 0;
    while let Some((chunk, frames)) = render.next_block(s) {
        consume(chunk, frames, elapsed);
        elapsed += frames;
    }
    // Routed contributors and the target can have processing in series. The sum provides
    // a tail horizon even when an upstream effect rings after its last source clip.
    let tail = std::iter::once(track)
        .chain(feeds.iter().copied())
        .map(|track| active_track_tail(&render.eng, s, track))
        .fold(0_usize, usize::saturating_add)
        .max(minimum_tail);
    if tail > max.saturating_sub(len) {
        return None;
    }
    render.total = render.total.saturating_add(tail);
    while let Some((chunk, frames)) = render.next_block(s) {
        consume(chunk, frames, elapsed);
        elapsed += frames;
    }
    (elapsed == len + tail && successful_strip_capture(s, &render)).then_some(())
}

fn successful_strip_capture(s: &Session, render: &RangeRender) -> bool {
    render.strip.is_none_or(|id| successful_track_capture(s, &render.eng, id))
}

fn successful_track_capture(s: &Session, engine: &MixEngine, id: TrackId) -> bool {
    let (Some(strip), Some(track)) = (engine.strips.get(&id), s.track(id)) else { return false };
    let cache = strip.frozen_audio.as_ref().and_then(|_| soundcraft_model::freeze::cache(s, track));
    (cache.is_some() || track.instrument.is_none() || strip.instrument.is_some())
        && strip.failures.count == 0
        && track.mixer.inserts.iter().zip(&strip.plugins).enumerate().all(|(index, (insert, slot))| {
            cache.is_some_and(|cache| cache.covers(index)) || insert.as_ref().is_none_or(|insert| !insert.active || insert.bypass) || slot.is_some()
        })
}

fn active_track_tail(engine: &MixEngine, session: &Session, track: TrackId) -> usize {
    let (Some(strip), Some(track)) = (engine.strips.get(&track), session.track(track)) else { return 0 };
    let tail = strip.instrument.as_ref().filter(|plugin| !plugin.failed).map_or(0, |plugin| plugin.plugin.tail_samples());
    let scale = track.instrument.as_ref().map_or(1.0, super::drum_pattern::tail_scale);
    let tail = (tail as f64 * scale).ceil() as usize;
    track
        .mixer
        .inserts
        .iter()
        .zip(&strip.plugins)
        .filter_map(|(insert, plugin)| {
            let insert = insert.as_ref()?;
            let plugin = plugin.as_ref()?;
            (insert.active && !insert.bypass && !plugin.failed).then(|| plugin.plugin.tail_samples())
        })
        .fold(tail, usize::saturating_add)
}

fn track_render_session(s: &Session, track: TrackId, isolate: Option<Range>) -> Session {
    let mut solo = s.clone();
    // Multichannel tracks render into a main mix of their own format (straight through).
    let fmt = s.track(track).map_or(ChannelFormat::Stereo, |t| if t.channels() > 2 { t.format } else { ChannelFormat::Stereo });
    solo.outputs = vec![soundcraft_model::OutputPath { name: "Out".into(), first_channel: 0, format: fmt }];
    for t in &mut solo.tracks {
        if t.id == track {
            if let Some(range) = isolate
                && let Some(playlist) = t.playlist_mut()
            {
                playlist.clips.retain(|clip| clip.range().overlaps(&range));
            }
            t.mixer.volume_db = 0.0;
            t.mixer.mute = false;
            t.mixer.solo = false;
            t.mixer.output = Route::Main;
            t.mixer.pan = match t.channels() {
                1 => vec![0.0],
                _ => vec![-1.0, 1.0],
            };
            t.automation.retain(|l| matches!(l.param, AutoParam::Plugin { .. }));
            t.mixer.sends.iter_mut().for_each(|x| *x = None);
            t.mixer.surround = None;
        } else {
            t.inactive = true;
        }
    }
    solo
}

fn fold_committed_mono(s: &Session, track: TrackId, mut out: Vec<Vec<f32>>) -> Vec<Vec<f32>> {
    // Undo the centre pan law on a mono track.
    let mono_output = s.track(track).is_some_and(|track| {
        track.channels() == 1 && (track.kind != super::TrackKind::Audio || super::insert_processing_width(track, main_channels(s), usize::MAX) == 1)
    });
    if mono_output && !out.is_empty() {
        out.truncate(1);
        for sample in &mut out[0] {
            *sample *= std::f32::consts::SQRT_2;
        }
    }
    out
}
