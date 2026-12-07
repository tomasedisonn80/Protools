//! Elastic analysis markers are source positions. Editing them does not stretch or replace audio.
use super::{bad, clip_ids_param, clip_warp::analysis::geometry, position_param};
use crate::{Engine, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use soundcraft_model::{Clip, ClipId, Session, SourceId};
use soundcraft_time::Samples;
use std::collections::{BTreeMap, BTreeSet};

const ANALYZE: &str = "clip.analyze_elastic_events";
const EDIT: &str = "clip.edit_elastic_event";
const QUERY: &str = "clip.elastic_events";
const THRESHOLD: &str = "clip.elastic_event_confidence";
pub(super) const FLAG_PREFIX: &str = "elastic.analysis.";
pub const ELASTIC_ANALYSIS_VIEW: &str = "elastic_analysis";
const MAX_MARKERS: usize = 8192;
const ANALYSIS_RATE: usize = 12_000;
const MAX_ANALYSIS_SECONDS: usize = 300;

#[derive(Serialize, Deserialize)]
struct Analysis {
    source: SourceId,
    sample_rate: u32,
    markers: Vec<Samples>,
    #[serde(default)]
    confidence: BTreeMap<Samples, f32>,
    #[serde(default)]
    threshold: f32,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    suppressed: BTreeSet<Samples>,
}

fn key(id: ClipId) -> String {
    format!("{FLAG_PREFIX}{}=", id.0)
}

fn entry<'a>(s: &'a Session, key: &str) -> Option<&'a str> {
    use std::ops::Bound;
    s.edit.flags.range::<str, _>((Bound::Included(key), Bound::Unbounded)).next().map(String::as_str).filter(|flag| flag.starts_with(key))
}

fn read(s: &Session, id: ClipId, source: SourceId) -> Option<Analysis> {
    let key = key(id);
    let analysis: Analysis = serde_json::from_str(entry(s, &key)?.strip_prefix(&key)?).ok()?;
    (analysis.source == source
        && analysis.sample_rate == s.sample_rate.hz()
        && analysis.markers.len() <= MAX_MARKERS
        && analysis.markers.first().is_none_or(|first| *first >= 0)
        && analysis.markers.is_sorted_by(|a, b| a < b)
        && (0.0..=1.0).contains(&analysis.threshold)
        && analysis.suppressed.len() <= MAX_MARKERS
        && analysis.suppressed.iter().all(|position| *position >= 0)
        && analysis.confidence.len() <= analysis.markers.len()
        && analysis.confidence.iter().all(|(marker, score)| analysis.markers.binary_search(marker).is_ok() && (0.0..=1.0).contains(score)))
    .then_some(analysis)
}

fn save(s: &mut Session, id: ClipId, analysis: &Analysis, command: &str) -> Result<()> {
    let key = key(id);
    let encoded = serde_json::to_string(analysis).map_err(|err| bad(command, err.to_string()))?;
    if let Some(old) = entry(s, &key).map(str::to_owned) {
        s.edit.flags.remove(&old);
    }
    s.edit.flags.insert(key + &encoded);
    Ok(())
}

#[derive(Clone, Copy, Serialize)]
pub struct ElasticEvent {
    /// Sample address in the clip's original audio source.
    pub source: Samples,
    /// Position on the current edit timeline.
    pub at: Samples,
    /// Present for detected events. Manual and legacy markers remain visible.
    pub confidence: Option<f32>,
}

pub fn elastic_events(s: &Session, clip: &Clip) -> Option<Vec<ElasticEvent>> {
    let geometry = geometry(s, clip)?;
    let analysis = read(s, clip.id, geometry.source)?;
    let Analysis { confidence, threshold, markers, .. } = analysis;
    Some(
        markers
            .into_iter()
            .filter_map(|marker| {
                let confidence = confidence.get(&marker).copied();
                if confidence.is_some_and(|score| score < threshold) {
                    return None;
                }
                Some(ElasticEvent { source: marker, at: geometry.target_at(marker)?, confidence })
            })
            .filter(|event| clip.range().contains(event.at))
            .collect(),
    )
}

pub fn elastic_event_threshold(s: &Session, clip: &Clip) -> Option<f32> {
    read(s, clip.id, geometry(s, clip)?.source).map(|analysis| analysis.threshold)
}

pub(super) fn threshold(e: &mut Engine, p: &Value) -> Result<Value> {
    let clip = selected(e, p, THRESHOLD)?;
    let source = geometry(e.session(), clip).ok_or_else(|| bad(THRESHOLD, "the clip's analysis source is unavailable"))?.source;
    let id = clip.id;
    let mut analysis = read(e.session(), id, source).ok_or_else(|| bad(THRESHOLD, "analyze the clip before filtering events"))?;
    let threshold = p
        .get("threshold")
        .and_then(Value::as_f64)
        .filter(|value| (0.0..=1.0).contains(value))
        .ok_or_else(|| bad(THRESHOLD, "choose a confidence threshold from 0 to 1"))?;
    analysis.threshold = threshold as f32;
    save(e.session_mut(), id, &analysis, THRESHOLD)?;
    Ok(json!({"threshold": analysis.threshold}))
}

fn selected<'a>(e: &'a Engine, p: &Value, command: &str) -> Result<&'a Clip> {
    let ids = clip_ids_param(e, p);
    let [id] = ids.as_slice() else { return Err(bad(command, "select one audio clip to analyze")) };
    e.session().find_clip(*id).map(|(_, clip)| clip).filter(|clip| clip.is_audio()).ok_or_else(|| bad(command, "select one audio clip to analyze"))
}

pub(super) fn query(e: &mut Engine, p: &Value) -> Result<Value> {
    let clip = selected(e, p, QUERY)?;
    Ok(json!({"events": elastic_events(e.session(), clip), "threshold": elastic_event_threshold(e.session(), clip)}))
}

pub(super) fn analyze(e: &mut Engine, p: &Value) -> Result<Value> {
    let clip = selected(e, p, ANALYZE)?;
    let geometry = geometry(e.session(), clip).ok_or_else(|| bad(ANALYZE, "the clip's analysis source is unavailable"))?;
    let source = geometry.source;
    let id = clip.id;
    let audio = e.session().pool.get(source).ok_or_else(|| bad(ANALYZE, "the clip's audio is unavailable"))?;
    let rate = e.session().sample_rate.hz() as usize;
    let factor = rate.div_ceil(ANALYSIS_RATE).max(1);
    let analysis_rate = rate as f32 / factor as f32;
    let start = usize::try_from(geometry.offset).map_err(|_| bad(ANALYZE, "the clip's source offset is invalid"))?;
    let length = geometry.length as usize;
    let end = start.saturating_add(length).min(audio.frames());
    if end <= start || end - start > MAX_ANALYSIS_SECONDS * rate {
        return Err(bad(ANALYZE, "select an audio clip with up to five minutes of online audio"));
    }
    // Let the detector see attacks at either trim boundary. Padding maps back to source samples.
    let padding = (analysis_rate * 0.1) as usize;
    let channels: Vec<Vec<f32>> = audio
        .buffer
        .channels
        .iter()
        .take(2)
        .filter_map(|c| c.get(start..end))
        .map(|c| {
            std::iter::repeat_n(0.0, padding)
                .chain(c.chunks(factor).map(|group| group.iter().sum::<f32>() / group.len() as f32))
                .chain(std::iter::repeat_n(0.0, padding))
                .collect()
        })
        .collect();
    let events = soundcraft_dsp::offline::detect_transient_events(&channels, analysis_rate, 0.5);
    let previous = read(e.session(), id, source);
    let threshold = previous.as_ref().map_or(0.0, |analysis| analysis.threshold);
    let mut manual = BTreeSet::new();
    let mut suppressed = BTreeSet::new();
    if let Some(previous) = previous {
        manual.extend(previous.markers.into_iter().filter(|marker| !previous.confidence.contains_key(marker)));
        suppressed = previous.suppressed;
    }
    let mut confidence = BTreeMap::<Samples, f32>::new();
    for event in events {
        let edge = (analysis_rate * 0.005) as usize;
        let sample = start + event.sample.saturating_sub(padding) * factor;
        if event.sample.saturating_add(edge) >= padding && sample < end {
            let address = sample as Samples;
            if !manual.contains(&address) && !suppressed.contains(&address) && confidence.len() + manual.len() < MAX_MARKERS {
                confidence.entry(address).and_modify(|score| *score = score.max(event.confidence)).or_insert(event.confidence);
            }
        }
    }
    let markers = manual.into_iter().chain(confidence.keys().copied()).collect::<BTreeSet<_>>().into_iter().collect();
    let analysis = Analysis { source, sample_rate: rate as u32, markers, confidence, threshold, suppressed };
    save(e.session_mut(), id, &analysis, ANALYZE)?;
    Ok(json!({"count": analysis.markers.len()}))
}

/// Discard every manual marker, suppression and confidence threshold, then run the detector again.
/// The clip, its source audio and its warp anchors are untouched.
pub(super) fn reset(e: &mut Engine, p: &Value) -> Result<Value> {
    const RESET: &str = "clip.reset_elastic_analysis";
    let clip = selected(e, p, RESET)?;
    let id = clip.id;
    let key = key(id);
    if let Some(old) = entry(e.session(), &key).map(str::to_owned) {
        e.session_mut().edit.flags.remove(&old);
    }
    analyze(e, p)
}

pub(super) fn edit(e: &mut Engine, p: &Value) -> Result<Value> {
    let clip = selected(e, p, EDIT)?;
    if clip.edit_locked || clip.time_locked {
        return Err(bad(EDIT, format!("unlock `{}` to edit its analysis markers", clip.name)));
    }
    let geometry = geometry(e.session(), clip).ok_or_else(|| bad(EDIT, "the clip's analysis source is unavailable"))?;
    let source = geometry.source;
    let id = clip.id;
    let mut analysis = read(e.session(), id, source).ok_or_else(|| bad(EDIT, "analyze the clip before editing its events"))?;
    let mut confidence = None;
    let mut removed = None;
    if let Some(marker) = p.get("source") {
        let marker = marker.as_i64().ok_or_else(|| bad(EDIT, "`source` must be a source sample address"))?;
        let index = analysis.markers.binary_search(&marker).map_err(|_| bad(EDIT, "the analysis event was not found"))?;
        analysis.markers.remove(index);
        confidence = analysis.confidence.remove(&marker);
        removed = Some(marker);
    }
    if let Some(at) = position_param(e, EDIT, p, "at")? {
        if !clip.range().contains(at) {
            return Err(bad(EDIT, "place the analysis event inside the clip"));
        }
        let marker = geometry.source_at(at).ok_or_else(|| bad(EDIT, "place the event inside the source audio"))?;
        analysis.suppressed.remove(&marker);
        match analysis.markers.binary_search(&marker) {
            Ok(_) if p.get("source").is_some() => return Err(bad(EDIT, "another analysis event already occupies that sample")),
            Ok(_) => {}
            Err(_) if analysis.markers.len() == MAX_MARKERS => return Err(bad(EDIT, "the clip analysis has reached its marker limit")),
            Err(index) => {
                analysis.markers.insert(index, marker);
                if let Some(score) = confidence {
                    analysis.confidence.insert(marker, score);
                }
            }
        }
    } else if let Some(marker) = removed {
        if analysis.suppressed.len() == MAX_MARKERS && !analysis.suppressed.contains(&marker) {
            return Err(bad(EDIT, "the clip analysis has reached its suppression limit"));
        }
        analysis.suppressed.insert(marker);
    } else {
        return Err(bad(EDIT, "choose an event to remove or a timeline position to add"));
    }
    save(e.session_mut(), id, &analysis, EDIT)?;
    Ok(json!({"count": analysis.markers.len()}))
}
