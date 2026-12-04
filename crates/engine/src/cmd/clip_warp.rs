//! Saved source anchors and local rendering of warped audio.

use super::{bad, clip_ids_param, more_util, position_param};
use crate::{Engine, Result, io};
use craft_audio::AudioBuffer;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use soundcraft_model::{Clip, ClipContent, ClipId, FileFormat, Session, SourceId, TrackId};
use soundcraft_time::{MAX_POSITION, Range, Samples, to_samples};

pub(super) mod analysis;
pub(super) mod interior;
pub(crate) mod live;
pub(crate) mod tempo;

const SET: &str = "clip.warp_anchors";
const QUERY: &str = "clip.warp_map";
const MOVE: &str = "clip.warp_exterior";
const PREVIEW: &str = "clip.warp_exterior_preview";
const RESET: &str = "clip.reset_warp";
const MAX_ANCHORS: usize = 4096;

#[derive(Clone, Copy, Deserialize, Serialize)]
struct Anchor {
    source: Samples,
    target: Samples,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
struct SourceSpan {
    id: SourceId,
    offset: Samples,
    length: Samples,
}

/// Both anchor coordinates are clip-relative. The original clip's start follows any region move.
#[derive(Deserialize, Serialize)]
struct Warp {
    source: SourceSpan,
    anchors: Vec<Anchor>,
    original_start_delta: Samples,
    target_length: Samples,
    rendered: Option<SourceId>,
    #[serde(default)]
    exterior_events: [Option<Anchor>; 2],
    #[serde(default)]
    follow: Option<tempo::Follow>,
}

impl Warp {
    fn points(&self) -> impl Iterator<Item = Anchor> + '_ {
        [Anchor { source: 0, target: 0 }]
            .into_iter()
            .chain(self.exterior_events[0])
            .chain(self.anchors.iter().copied())
            .chain(self.exterior_events[1])
            .chain([Anchor { source: self.source.length, target: self.target_length }])
    }
}

fn prefix(id: ClipId) -> String {
    format!("elastic.warp.{}=", id.0)
}

pub(super) fn has_anchors(s: &Session, id: ClipId) -> bool {
    record(s, id).is_some()
}

fn record(s: &Session, id: ClipId) -> Option<&str> {
    let key = prefix(id);
    s.edit.flags.range(key.clone()..).next()?.strip_prefix(&key)
}

fn read(s: &Session, id: ClipId) -> Option<Warp> {
    let warp: Warp = serde_json::from_str(record(s, id)?).ok()?;
    (valid_positions(warp.anchors.iter().map(|pin| pin.source), warp.source.length)
        && valid_positions(warp.anchors.iter().map(|pin| pin.target), warp.target_length)
        && !warp.anchors.is_empty()
        && warp.anchors.len() <= MAX_ANCHORS
        && warp.follow.as_ref().is_none_or(|follow| follow.valid(warp.source.length)))
    .then_some(warp)
}

fn valid_positions(points: impl Iterator<Item = Samples>, length: Samples) -> bool {
    let mut previous = 0;
    for point in points {
        if point <= previous || point >= length {
            return false;
        }
        previous = point;
    }
    true
}

fn encode(warp: &Warp, command: &str) -> Result<String> {
    serde_json::to_string(warp).map_err(|err| bad(command, err.to_string()))
}

fn store(s: &mut Session, id: ClipId, encoded: String) {
    forget_record(s, id);
    s.edit.flags.insert(prefix(id) + &encoded);
}

pub(super) fn forget(s: &mut Session, id: ClipId) {
    soundcraft_model::elastic_playback::clear(&mut s.edit, id);
    forget_record(s, id);
}

fn forget_record(s: &mut Session, id: ClipId) {
    s.edit.flags.remove(&rendered_key(id));
    let key = prefix(id);
    if let Some(existing) = s.edit.flags.range(key.clone()..).next().filter(|entry| entry.starts_with(&key)).cloned() {
        s.edit.flags.remove(&existing);
    }
}

pub(super) fn original(s: &Session, id: ClipId) -> Option<(SourceId, Samples, Samples)> {
    let warp = read(s, id)?;
    s.source(warp.source.id)?;
    Some((warp.source.id, warp.source.offset, warp.source.length))
}

pub(crate) fn has_rendered_warp(s: &Session, id: ClipId) -> bool {
    // The markers are maintained alongside the map so callers need not decode its anchors.
    s.edit.flags.contains(&rendered_key(id)) || (has_anchors(s, id) && has_live_recipe(s, id))
}

fn has_live_recipe(s: &Session, id: ClipId) -> bool {
    let key = format!("{}{}=", soundcraft_model::elastic_playback::PLAN, id.0);
    s.edit.flags.range(key.clone()..).next().is_some_and(|flag| flag.starts_with(&key))
}

fn rendered_key(id: ClipId) -> String {
    format!("elastic.warp_rendered.{}", id.0)
}

fn selected<'a>(e: &'a Engine, p: &Value, command: &str) -> Result<(TrackId, &'a Clip)> {
    let ids = clip_ids_param(e, p);
    let [id] = ids.as_slice() else { return Err(bad(command, "select one audio clip")) };
    e.session().find_clip(*id).filter(|(_, clip)| clip.is_audio()).ok_or_else(|| bad(command, "select one audio clip"))
}

fn ensure_unlocked(clip: &Clip, command: &str) -> Result<()> {
    if clip.edit_locked || clip.time_locked {
        return Err(bad(command, format!("unlock `{}` to edit its Warp anchors", clip.name)));
    }
    Ok(())
}

fn basis(s: &Session, clip: &Clip) -> Result<SourceSpan> {
    if let Some((id, offset, length)) = super::clip::legacy_warp_original(s, clip.id) {
        return Ok(SourceSpan { id, offset, length });
    }
    let ClipContent::Audio { source, offset } = clip.content else { return Err(bad(QUERY, "select one audio clip")) };
    let ratio = if clip.stretch.is_finite() && clip.stretch > 0.0 { clip.stretch } else { 1.0 };
    Ok(SourceSpan { id: source, offset, length: to_samples(clip.length as f64 / ratio).max(1) })
}

/// Retain both time axes of the saved Warp recipe on a copied session's new sample grid.
pub(crate) fn convert_copy_rate(s: &mut Session, scale: crate::io::copy_rate::CopyRate) -> Result<()> {
    const COMMAND: &str = "session.save_copy";
    let records: Vec<_> = s
        .edit
        .flags
        .iter()
        .filter_map(|flag| {
            let (id, _) = flag.strip_prefix("elastic.warp.")?.split_once('=')?;
            Some(ClipId(id.parse().ok()?))
        })
        .collect();
    for id in records {
        let mut warp = read(s, id).ok_or_else(|| bad(COMMAND, "a saved Warp map cannot be converted"))?;
        let old_offset = warp.source.offset;
        let target_length = scale.at(warp.target_length)?;
        warp.source.offset = scale.at(old_offset)?;
        warp.source.length = scale.at(old_offset.saturating_add(warp.source.length))? - warp.source.offset;
        warp.target_length =
            s.all_clips().find(|clip| clip.id == id).map(|clip| clip.length).filter(|len| len.abs_diff(target_length) <= 1).unwrap_or(target_length);
        warp.original_start_delta = scale.at(warp.original_start_delta)?;
        for point in warp.anchors.iter_mut().chain(warp.exterior_events.iter_mut().flatten()) {
            point.source = scale.at(old_offset.saturating_add(point.source))? - warp.source.offset;
            point.target = scale.at(point.target)?;
        }
        if let Some(follow) = &mut warp.follow {
            follow.start_sample = scale.at(follow.start_sample)?;
            for pin in &mut follow.pins {
                pin.source = scale.at(old_offset.saturating_add(pin.source))? - warp.source.offset;
            }
            if !follow.valid(warp.source.length) {
                return Err(bad(COMMAND, "the new sample rate cannot represent the musical Warp anchors"));
            }
        }
        if !valid_positions(warp.anchors.iter().map(|point| point.source), warp.source.length)
            || !valid_positions(warp.anchors.iter().map(|point| point.target), warp.target_length)
        {
            return Err(bad(COMMAND, "the new sample rate cannot represent all saved Warp anchors"));
        }
        let rendered = warp.rendered.is_some();
        store(s, id, encode(&warp, COMMAND)?);
        if rendered {
            s.edit.flags.insert(rendered_key(id));
        }
    }
    Ok(())
}

fn current_warp(s: &Session, clip: &Clip, command: &str) -> Result<Option<Warp>> {
    let Some(warp) = read(s, clip.id) else {
        return if record(s, clip.id).is_some() { Err(bad(command, "the saved Warp anchors are invalid")) } else { Ok(None) };
    };
    let valid = match warp.rendered {
        Some(source) => matches!(clip.content, ClipContent::Audio { source: current, offset: 0 } if current == source) && clip.stretch == 1.0,
        None if has_live_recipe(s, clip.id) => {
            matches!(clip.content, ClipContent::Audio { source, offset } if source == warp.source.id && offset == warp.source.offset)
        }
        None => {
            let current = basis(s, clip)?;
            current.id == warp.source.id && current.offset == warp.source.offset && current.length == warp.source.length
        }
    };
    if !valid || clip.length != warp.target_length {
        return Err(bad(command, "the clip's audio or trim has changed since its Warp anchors were saved"));
    }
    Ok(Some(warp))
}

#[derive(Clone, Debug, Serialize)]
pub struct WarpAnchor {
    pub source: Samples,
    pub target: Samples,
}

#[derive(Clone, Debug, Serialize)]
pub struct WarpMap {
    pub anchors: Vec<WarpAnchor>,
    pub source_length: Samples,
    pub source_offset: Samples,
    pub start: Samples,
    pub end: Samples,
    pub exterior_rendered: bool,
    pub timing_edited: bool,
    pub follows_session_tempo: bool,
}

pub fn warp_map(s: &Session, clip: &Clip) -> Result<WarpMap> {
    let warp = current_warp(s, clip, QUERY)?;
    let source = match &warp {
        Some(warp) => warp.source,
        None => basis(s, clip)?,
    };
    let anchors = warp
        .iter()
        .flat_map(|warp| &warp.anchors)
        .map(|pin| WarpAnchor { source: pin.source, target: clip.start.saturating_add(pin.target) })
        .collect();
    Ok(WarpMap {
        anchors,
        source_length: source.length,
        source_offset: source.offset,
        start: clip.start,
        end: clip.end(),
        exterior_rendered: warp
            .as_ref()
            .is_some_and(|warp| warp.rendered.is_some() || soundcraft_model::elastic_playback::PlaybackPlan::for_clip(s, clip).is_some()),
        timing_edited: crate::edit::clip_needs_elastic_resolution(s, clip),
        follows_session_tempo: warp.is_some_and(|warp| warp.follow.is_some()),
    })
}

pub(super) fn query(e: &mut Engine, p: &Value) -> Result<Value> {
    let (_, clip) = selected(e, p, QUERY)?;
    Ok(json!(warp_map(e.session(), clip)?))
}

pub(super) fn set_anchors(e: &mut Engine, p: &Value) -> Result<Value> {
    let (_, clip) = selected(e, p, SET)?;
    ensure_unlocked(clip, SET)?;
    let s = e.session();
    if current_warp(s, clip, SET)?.is_some() && has_rendered_warp(s, clip.id) {
        return Err(bad(SET, "reset Warp timing before changing the source anchors"));
    }
    let points = p
        .get("anchors")
        .and_then(Value::as_array)
        .filter(|points| (1..=MAX_ANCHORS).contains(&points.len()))
        .ok_or_else(|| bad(SET, format!("enter 1 to {MAX_ANCHORS} source sample offsets")))?;
    let source = basis(s, clip)?;
    let mut anchors = Vec::with_capacity(points.len());
    for point in points {
        let sample = point.as_i64().ok_or_else(|| bad(SET, "enter whole source sample offsets"))?;
        let target = to_samples(sample as f64 * clip.length as f64 / source.length as f64);
        anchors.push(Anchor { source: sample, target });
    }
    if !valid_positions(anchors.iter().map(|pin| pin.source), source.length) || !valid_positions(anchors.iter().map(|pin| pin.target), clip.length) {
        return Err(bad(SET, "anchor offsets must be in ascending order, distinct, and inside both source and target spans"));
    }
    let warp =
        Warp { source, anchors, original_start_delta: 0, target_length: clip.length, rendered: None, exterior_events: [None; 2], follow: None };
    let encoded = encode(&warp, SET)?;
    let id = clip.id;
    store(e.session_mut(), id, encoded);
    query(e, p)
}

#[derive(Clone, Copy)]
enum Edge {
    Left,
    Right,
}

struct Exterior {
    edge: Edge,
    pin: Anchor,
    transient: Anchor,
    range: Range,
}

impl Exterior {
    fn new(warp: &Warp, clip: &Clip, source: Samples, target: Samples) -> Result<Self> {
        let first = warp.anchors[0];
        let last = warp.anchors[warp.anchors.len() - 1];
        let (edge, pin) = if 0 < source && source < first.source {
            (Edge::Left, first)
        } else if last.source < source && source < warp.source.length {
            (Edge::Right, last)
        } else {
            return Err(bad(MOVE, "choose a source transient outside the first or last anchor and inside the clip"));
        };
        let pinned = clip.start.saturating_add(pin.target);
        let source_distance = source.abs_diff(pin.source) as f64;
        let target_distance = match edge {
            Edge::Left => pinned.saturating_sub(target),
            Edge::Right => target.saturating_sub(pinned),
        };
        if target_distance <= 0 {
            return Err(bad(MOVE, "the destination must stay on the same side of its anchor"));
        }
        let ratio = target_distance as f64 / source_distance;
        let range = match edge {
            Edge::Left => Range { start: pinned.saturating_sub(to_samples(pin.source as f64 * ratio)), end: clip.end() },
            Edge::Right => Range { start: clip.start, end: pinned.saturating_add(to_samples((warp.source.length - pin.source) as f64 * ratio)) },
        };
        Ok(Self { edge, pin, range, transient: Anchor { source, target: target - range.start } })
    }

    fn segments(&self, clip: &Clip, warp: &Warp) -> [Segment; 2] {
        let pin = (clip.start + self.pin.target).saturating_sub(self.range.start);
        self.changed_spans(warp.source.length, pin)
    }

    fn check_timeline(&self) -> Result<()> {
        if self.range.start < 0 || self.range.end > MAX_POSITION {
            return Err(bad(MOVE, "the warped clip must fit on the timeline"));
        }
        Ok(())
    }

    fn preview(&self, s: &Session, track: TrackId, clip: &Clip, warp: &Warp) -> ExteriorWarpPreview {
        let algorithm = s.track(track).and_then(|track| track.elastic.as_deref());
        let (processor, minimum, maximum) = processor_limits(algorithm);
        let mut start = match self.edge {
            Edge::Left => self.range.start,
            Edge::Right => clip.start + self.pin.target,
        };
        let segments = self.segments(clip, warp).map(|segment| {
            let ratio = segment.target_len as f64 / segment.source_len as f64;
            let end = start.saturating_add(segment.target_len);
            let preview = ExteriorWarpSegment {
                source_start: segment.source_start,
                source_end: segment.source_start + segment.source_len,
                start,
                end,
                ratio,
                supported: (minimum..=maximum).contains(&ratio),
            };
            start = end;
            preview
        });
        ExteriorWarpPreview { processor, minimum, maximum, segments, fits_timeline: self.check_timeline().is_ok() }
    }

    fn changed_spans(&self, source_len: Samples, pinned_target: Samples) -> [Segment; 2] {
        let transient = self.transient;
        match self.edge {
            Edge::Left => [
                Segment { source_start: 0, source_len: transient.source, target_len: transient.target },
                Segment {
                    source_start: transient.source,
                    source_len: self.pin.source - transient.source,
                    target_len: pinned_target - transient.target,
                },
            ],
            Edge::Right => [
                Segment {
                    source_start: self.pin.source,
                    source_len: transient.source - self.pin.source,
                    target_len: transient.target - pinned_target,
                },
                Segment {
                    source_start: transient.source,
                    source_len: source_len - transient.source,
                    target_len: self.range.len() - transient.target,
                },
            ],
        }
    }
}

struct Segment {
    source_start: Samples,
    source_len: Samples,
    target_len: Samples,
}

#[derive(Clone, Debug, Serialize)]
pub struct ExteriorWarpSegment {
    pub source_start: Samples,
    pub source_end: Samples,
    pub start: Samples,
    pub end: Samples,
    pub ratio: f64,
    pub supported: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct ExteriorWarpPreview {
    pub processor: &'static str,
    pub minimum: f64,
    pub maximum: f64,
    pub segments: [ExteriorWarpSegment; 2],
    pub fits_timeline: bool,
}

impl ExteriorWarpPreview {
    fn ensure_supported(&self) -> Result<()> {
        if let Some(segment) = self.segments.iter().find(|segment| !segment.supported) {
            return Err(bad(
                MOVE,
                format!(
                    "timeline samples {}–{} (source {}–{}) need {:.3}×. {} supports {}–{}×. Choose a different target sample",
                    segment.start, segment.end, segment.source_start, segment.source_end, segment.ratio, self.processor, self.minimum, self.maximum,
                ),
            ));
        }
        Ok(())
    }
}

pub fn preview_exterior_warp(s: &Session, track: TrackId, clip: &Clip, source: Samples, target: Samples) -> Result<ExteriorWarpPreview> {
    let warp = current_warp(s, clip, PREVIEW)?.ok_or_else(|| bad(PREVIEW, "set at least one Warp anchor before moving an exterior transient"))?;
    let exterior = Exterior::new(&warp, clip, source, target.clamp(-MAX_POSITION, MAX_POSITION))?;
    Ok(exterior.preview(s, track, clip, &warp))
}

pub(super) fn preview(e: &mut Engine, p: &Value) -> Result<Value> {
    let (track, clip) = selected(e, p, PREVIEW)?;
    let (source, target) = exterior_params(e, p, PREVIEW)?;
    Ok(json!(preview_exterior_warp(e.session(), track, clip, source, target)?))
}

fn exterior_params(e: &Engine, p: &Value, command: &str) -> Result<(Samples, Samples)> {
    let source = p.get("source").and_then(Value::as_i64).ok_or_else(|| bad(command, "enter the transient's original source sample offset"))?;
    let target = position_param(e, command, p, "target")?.ok_or_else(|| bad(command, "enter the transient's target position"))?;
    Ok((source, target))
}

fn processor_limits(algorithm: Option<&str>) -> (&'static str, f64, f64) {
    // Varispeed interpolates the source and the pitch-preserving DSP limits the ratio internally.
    match algorithm {
        Some("rhythmic") => ("Rhythmic", 0.1, 10.0),
        Some("monophonic") => ("Monophonic", 0.1, 10.0),
        Some("x-form") => ("Rendered (High Quality)", 0.1, 10.0),
        None | Some("varispeed") => ("Varispeed", 0.05, 20.0),
        _ => ("Polyphonic", 0.1, 10.0),
    }
}

/// Rerender an already-authored map with another Elastic mode, keeping every timing coordinate.
pub(super) fn reprocess(s: &mut Session, clip: &mut Clip, algorithm: &str, command: &str) -> Result<()> {
    let mut warp = current_warp(s, clip, command)?.ok_or_else(|| bad(command, "the saved Warp anchors are unavailable"))?;
    let audio = render_saved_warp(s, clip, &warp, algorithm, command)?;
    let source = io::add_source(s, &format!("{}-Warp", clip.name), audio, None, FileFormat::Wav);
    clip.content = ClipContent::Audio { source, offset: 0 };
    clip.stretch = 1.0;
    soundcraft_model::elastic_playback::clear(&mut s.edit, clip.id);
    warp.rendered = Some(source);
    store(s, clip.id, encode(&warp, command)?);
    s.edit.flags.insert(rendered_key(clip.id));
    Ok(())
}

pub(crate) fn regenerate_media(s: &Session, clip: &Clip, output: SourceId, algorithm: Option<&str>) -> Result<AudioBuffer> {
    const COMMAND: &str = "session.save_copy";
    let warp = current_warp(s, clip, COMMAND)?
        .filter(|warp| warp.rendered == Some(output) && warp.source.id != output)
        .ok_or_else(|| bad(COMMAND, "the saved Warp recipe does not describe this audio source"))?;
    render_saved_warp(s, clip, &warp, algorithm.unwrap_or("varispeed"), COMMAND)
}

fn render_saved_warp(s: &Session, clip: &Clip, warp: &Warp, algorithm: &str, command: &str) -> Result<AudioBuffer> {
    let audio = s.pool.get(warp.source.id).ok_or_else(|| bad(command, "the original clip audio is unavailable"))?;
    let width = audio.buffer.channels.len();
    io::refuse_longer(
        s,
        command,
        &clip.name,
        "adapt Elastic timing",
        warp.source.length.max(clip.length),
        io::render_limit(width).min(soundcraft_dsp::offline::MAX_OFFLINE_SAMPLES),
    )?;
    let segments = transfer_segments(warp, clip.start, algorithm, command)?;
    let stretch = (algorithm != "varispeed").then(|| more_util::time_stretcher(Some(algorithm)));
    let input_gain = super::clip_stretch_input::gain(s, clip.id);
    let sr = s.sample_rate.hz();
    let mut channels: Vec<_> = (0..width).map(|_| Vec::with_capacity(clip.length as usize)).collect();
    for segment in segments {
        let audio = segment.render(&audio.buffer.channels, clip, warp.source.offset, stretch, sr, input_gain);
        for (dst, segment) in channels.iter_mut().zip(audio) {
            dst.extend(segment);
        }
    }
    Ok(AudioBuffer { sample_rate: sr, channels })
}

fn transfer_segments(warp: &Warp, start: Samples, algorithm: &str, command: &str) -> Result<Vec<Segment>> {
    let points: Vec<_> = warp.points().collect();
    let (processor, minimum, maximum) = processor_limits(Some(algorithm));
    points
        .windows(2)
        .map(|points| {
            let a = points[0];
            let b = points[1];
            let source_len = b.source.saturating_sub(a.source);
            let target_len = b.target.saturating_sub(a.target);
            let ratio = target_len as f64 / source_len as f64;
            if source_len <= 0 || target_len <= 0 || !(minimum..=maximum).contains(&ratio) {
                let (from, to) = (start.saturating_add(a.target), start.saturating_add(b.target));
                return Err(bad(command, format!("timeline samples {from}–{to} need {ratio:.3}×. {processor} supports {minimum}–{maximum}×")));
            }
            Ok(Segment { source_start: a.source, source_len, target_len })
        })
        .collect()
}

pub(super) fn ensure_space(s: &Session, track: TrackId, clip: &Clip, range: Range, command: &str) -> Result<()> {
    if s.track(track).is_some_and(|track| {
        track.clips().iter().any(|neighbor| {
            neighbor.id != clip.id && neighbor.range().intersect(&range).is_some_and(|overlap| overlap.start < clip.start || overlap.end > clip.end())
        })
    }) {
        return Err(bad(command, "move neighboring clips to make room for the new Warp range"));
    }
    Ok(())
}

fn render(s: &Session, track: TrackId, clip: &Clip, warp: &Warp, exterior: &Exterior, input_gain: f32) -> Result<AudioBuffer> {
    let ClipContent::Audio { source, offset } = clip.content else { return Err(bad(MOVE, "select one audio clip")) };
    let fixed = s.pool.get(source).ok_or_else(|| bad(MOVE, "the current clip audio is unavailable"))?;
    let original = s.pool.get(warp.source.id).ok_or_else(|| bad(MOVE, "the original clip audio is unavailable"))?;
    let width = original.buffer.channels.len();
    if fixed.buffer.channels.len() != width || width == 0 {
        return Err(bad(MOVE, "the current and original clips must have matching audio channels"));
    }
    let limit = io::render_limit(width).min(soundcraft_dsp::offline::MAX_OFFLINE_SAMPLES);
    io::refuse_longer(s, MOVE, &clip.name, "warp", warp.source.length.max(exterior.range.len()), limit)?;
    let fixed_span = match exterior.edge {
        Edge::Left => exterior.pin.target..clip.length,
        Edge::Right => 0..exterior.pin.target,
    };
    let segments = exterior.segments(clip, warp);
    let algorithm = s.track(track).and_then(|track| track.elastic.as_deref());
    let stretch = algorithm.filter(|mode| *mode != "varispeed").map(|_| more_util::time_stretcher(algorithm));
    let sr = s.sample_rate;
    let [first, second] = segments.map(|segment| segment.render(&original.buffer.channels, clip, warp.source.offset, stretch, sr.hz(), input_gain));
    let channels = first
        .into_iter()
        .zip(second)
        .zip(&fixed.buffer.channels)
        .map(|((first, second), source)| {
            let mut output = Vec::with_capacity(exterior.range.len() as usize);
            let unchanged = soundcraft_mix::render_clip_source_span(source, clip, offset, fixed_span.clone());
            match exterior.edge {
                Edge::Left => {
                    output.extend(first);
                    output.extend(second);
                    output.extend(unchanged);
                }
                Edge::Right => {
                    output.extend(unchanged);
                    // When the fixed side was previously pitch-rendered, keep its existing pin sample.
                    output.extend(soundcraft_mix::render_clip_source_span(source, clip, offset, exterior.pin.target..exterior.pin.target + 1));
                    output.extend(first.into_iter().skip(1));
                    output.extend(second);
                }
            }
            output
        })
        .collect();
    Ok(AudioBuffer { sample_rate: sr.hz(), channels })
}

impl Segment {
    fn render(
        self,
        channels: &[Vec<f32>],
        clip: &Clip,
        original_offset: Samples,
        stretch: Option<more_util::TimeStretcher>,
        sr: u32,
        input_gain: f32,
    ) -> Vec<Vec<f32>> {
        let ratio = self.target_len as f64 / self.source_len as f64;
        let mut span = clip.clone();
        let offset = original_offset.saturating_add(self.source_start);
        if let Some(stretch) = stretch.filter(|_| self.target_len != self.source_len) {
            span.stretch = 1.0;
            span.length = self.source_len;
            let input: Vec<_> = channels
                .iter()
                .map(|pcm| {
                    soundcraft_mix::render_clip_source_span(pcm, &span, offset, 0..self.source_len).map(|sample| sample * input_gain).collect()
                })
                .collect();
            let mut output = stretch(&input, ratio, sr as f32);
            for (output, input) in output.iter_mut().zip(&input) {
                output.resize(self.target_len as usize, 0.0);
                // The transient or fixed anchor at the start lands on the specified sample.
                output[0] = input[0];
            }
            return output;
        }
        span.stretch = ratio;
        span.length = self.target_len;
        if input_gain != 1.0 {
            return super::clip_stretch_input::varispeed(channels, &span, offset, self.source_len + 1, input_gain, ratio);
        }
        channels.iter().map(|pcm| soundcraft_mix::render_clip_source_channel(pcm, &span, offset)).collect()
    }
}

fn set_range(clip: &mut Clip, range: Range) {
    let shift = clip.start - range.start;
    clip.start = range.start;
    clip.length = range.len();
    for (frame, _) in &mut clip.gain_env {
        *frame = frame.saturating_add(shift);
    }
    clip.clamp_fades();
}

fn warp_target(warp: &Warp, source: Samples) -> Samples {
    let points = warp.exterior_events[0]
        .into_iter()
        .chain(warp.anchors.iter().copied())
        .chain(warp.exterior_events[1])
        .chain([Anchor { source: warp.source.length, target: warp.target_length }]);
    let mut previous = Anchor { source: 0, target: 0 };
    for point in points {
        if source <= point.source {
            let fraction = (source - previous.source) as f64 / (point.source - previous.source) as f64;
            return previous.target + to_samples(fraction * (point.target - previous.target) as f64);
        }
        previous = point;
    }
    warp.target_length
}

fn peer_warp(s: &Session, clip: &Clip, leader: &Warp) -> Result<Warp> {
    if let Some(warp) = current_warp(s, clip, MOVE)? {
        return Ok(warp);
    }
    let source = basis(s, clip)?;
    if source.length != leader.source.length {
        return Err(bad(MOVE, "the grouped audio clips must cover the same source duration"));
    }
    let anchors: Vec<_> = leader
        .anchors
        .iter()
        .map(|pin| Anchor { source: pin.source, target: to_samples(pin.source as f64 * clip.length as f64 / source.length as f64) })
        .collect();
    if !valid_positions(anchors.iter().map(|pin| pin.target), clip.length) {
        return Err(bad(MOVE, "the grouped clip is too short for the Warp anchors"));
    }
    Ok(Warp { source, anchors, original_start_delta: 0, target_length: clip.length, rendered: None, exterior_events: [None; 2], follow: None })
}

pub(super) fn move_exterior(e: &mut Engine, p: &Value) -> Result<Value> {
    let (track, clip) = selected(e, p, MOVE)?;
    let (source, target) = exterior_params(e, p, MOVE)?;
    let input_db = super::clip_stretch_input::param(p, MOVE)?;
    let session = e.session();
    let warp = current_warp(session, clip, MOVE)?.ok_or_else(|| bad(MOVE, "set at least one Warp anchor before moving an exterior transient"))?;
    ensure_unlocked(clip, MOVE)?;
    Exterior::new(&warp, clip, source, target)?;
    let mut linked = vec![track];
    super::edit::add_group_members(session, &mut linked, false);
    let current = clip.start.saturating_add(warp_target(&warp, source));
    let delta = target.saturating_sub(current);
    let mut stashed = session.clone();
    let mut affected = vec![clip.id];
    for member in linked.into_iter().filter(|id| *id != track) {
        let Some(peer) = session
            .track(member)
            .filter(|track| !track.inactive)
            .and_then(|track| track.clips().iter().find(|peer| peer.is_audio() && peer.range().contains(current)))
        else {
            continue;
        };
        let map = peer_warp(session, peer, &warp)?;
        let peer_target = peer.start.saturating_add(warp_target(&map, source)).saturating_add(delta);
        apply_exterior(&mut stashed, member, peer, map, source, peer_target, None)?;
        affected.push(peer.id);
    }
    apply_exterior(&mut stashed, track, clip, warp, source, target, input_db)?;
    *e.session_mut() = stashed;
    let mut result = query(e, p)?;
    result["affected"] = json!(affected);
    Ok(result)
}

fn apply_exterior(
    s: &mut Session,
    track: TrackId,
    clip: &Clip,
    mut warp: Warp,
    source: Samples,
    target: Samples,
    input_db: Option<f64>,
) -> Result<()> {
    ensure_unlocked(clip, MOVE)?;
    let exterior = Exterior::new(&warp, clip, source, target)?;
    exterior.preview(s, track, clip, &warp).ensure_supported()?;
    exterior.check_timeline()?;
    ensure_space(s, track, clip, exterior.range, MOVE)?;
    let gain = input_db.map_or_else(|| super::clip_stretch_input::gain(s, clip.id), |db| soundcraft_dsp::db_to_gain(db as f32));
    let audio = if soundcraft_model::elastic_playback::realtime(s, track) { None } else { Some(render(s, track, clip, &warp, &exterior, gain)?) };

    let mut next = clip.clone();
    set_range(&mut next, exterior.range);
    let shift = clip.start - next.start;
    for pin in warp.anchors.iter_mut().chain(warp.exterior_events.iter_mut().flatten()) {
        pin.target += shift;
    }
    match exterior.edge {
        Edge::Left => warp.exterior_events[0] = Some(exterior.transient),
        Edge::Right => warp.exterior_events[1] = Some(exterior.transient),
    }
    warp.original_start_delta = warp.original_start_delta.saturating_add(shift);
    warp.target_length = next.length;

    if let Some(db) = input_db {
        super::clip_stretch_input::store(s, next.id, db);
    }
    install_rendered(s, track, next, warp, audio, MOVE)
}

fn install_rendered(s: &mut Session, track: TrackId, mut next: Clip, mut warp: Warp, audio: Option<AudioBuffer>, command: &str) -> Result<()> {
    tempo::recapture(s, &next, &mut warp, command)?;
    match audio {
        Some(audio) => save_rendered(s, &mut next, warp, audio, command)?,
        None => live::save_live(s, &mut next, warp, command)?,
    }
    replace(s, track, next);
    Ok(())
}

fn save_rendered(s: &mut Session, next: &mut Clip, mut warp: Warp, audio: AudioBuffer, command: &str) -> Result<()> {
    soundcraft_model::elastic_playback::clear(&mut s.edit, next.id);
    let source = io::add_source(s, &format!("{}-Warp", next.name), audio, None, FileFormat::Wav);
    warp.rendered = Some(source);
    let encoded = encode(&warp, command)?;
    next.content = ClipContent::Audio { source, offset: 0 };
    next.stretch = 1.0;
    let id = next.id;
    super::clip::clear_legacy_warp(s, id);
    s.edit.values.remove(&format!("clip.len0.{}", id.0));
    store(s, id, encoded);
    s.edit.flags.insert(rendered_key(id));
    Ok(())
}

pub(super) fn replace(s: &mut Session, track: TrackId, next: Clip) {
    let Some(playlist) = s.track_mut(track).and_then(|track| track.playlist_mut()) else { return };
    if let Some(current) = playlist.clips.iter_mut().find(|clip| clip.id == next.id) {
        *current = next;
    }
}

pub(super) fn restored(s: &Session, clip: &Clip, command: &str) -> Result<Option<Clip>> {
    let Some(warp) = current_warp(s, clip, command)? else { return Ok(None) };
    restore_source(s, clip, &warp, command).map(Some)
}

fn restore_source(s: &Session, clip: &Clip, warp: &Warp, command: &str) -> Result<Clip> {
    ensure_unlocked(clip, command)?;
    if s.pool.get(warp.source.id).is_none() {
        return Err(bad(command, "the original clip audio is unavailable"));
    }
    let start = clip.start.saturating_add(warp.original_start_delta);
    let end = start.saturating_add(warp.source.length);
    if start < 0 || end > MAX_POSITION {
        return Err(bad(command, "move the clip so the original Warp range fits on the timeline"));
    }
    let mut restored = clip.clone();
    set_range(&mut restored, Range { start, end });
    restored.content = ClipContent::Audio { source: warp.source.id, offset: warp.source.offset };
    restored.stretch = 1.0;
    Ok(restored)
}

pub(super) fn reset(e: &mut Engine, p: &Value) -> Result<Value> {
    let (track, clip) = selected(e, p, RESET)?;
    let s = e.session();
    if !crate::edit::clip_needs_elastic_resolution(s, clip) {
        return query(e, p);
    }

    let (next, retained) = match current_warp(s, clip, RESET)? {
        Some(mut warp) => {
            let next = restore_source(s, clip, &warp, RESET)?;
            for pin in &mut warp.anchors {
                pin.target = pin.source;
            }
            warp.original_start_delta = 0;
            warp.target_length = warp.source.length;
            warp.rendered = None;
            warp.exterior_events = [None; 2];
            warp.follow = None;
            (next, Some(encode(&warp, RESET)?))
        }
        None => (reset_legacy(s, clip)?, None),
    };
    ensure_space(s, track, clip, next.range(), RESET)?;

    let id = clip.id;
    let s = e.session_mut();
    soundcraft_model::elastic_playback::clear(&mut s.edit, id);
    super::clip::clear_legacy_warp(s, id);
    s.edit.values.remove(&format!("clip.len0.{}", id.0));
    if let Some(encoded) = retained {
        store(s, id, encoded);
    }
    replace(s, track, next);
    query(e, p)
}

fn reset_legacy(s: &Session, clip: &Clip) -> Result<Clip> {
    ensure_unlocked(clip, RESET)?;
    let mut next = clip.clone();
    if s.edit.values.contains_key(&crate::edit::elastic_key(clip.id, "src")) {
        let (source, offset, length) = super::clip::legacy_warp_original(s, clip.id)
            .filter(|(source, _, _)| s.pool.get(*source).is_some())
            .ok_or_else(|| bad(RESET, "the original clip audio is unavailable"))?;
        next.content = ClipContent::Audio { source, offset };
        next.length = length.max(1);
    } else if let Some(&length) = s.edit.values.get(&format!("clip.len0.{}", clip.id.0)) {
        next.length = to_samples(length).max(1);
    }
    if next.end() > MAX_POSITION {
        return Err(bad(RESET, "move the clip so the original Warp range fits on the timeline"));
    }
    next.stretch = 1.0;
    next.clamp_fades();
    Ok(next)
}
