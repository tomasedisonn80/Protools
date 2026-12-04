//! Elastic analysis markers are source positions. Editing them does not stretch or replace audio.
use super::{bad, clip_ids_param, position_param};
use crate::{Engine, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use soundcraft_model::{Clip, ClipContent, ClipId, Session, SourceId};
use soundcraft_time::{Samples, to_samples};

const ANALYZE: &str = "clip.analyze_elastic_events";
const EDIT: &str = "clip.edit_elastic_event";
const QUERY: &str = "clip.elastic_events";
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
        && analysis.markers.is_sorted_by(|a, b| a < b))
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

fn ratio(clip: &Clip) -> f64 {
    if clip.stretch.is_finite() && clip.stretch > 0.0 { clip.stretch } else { 1.0 }
}

#[derive(Clone, Copy, Serialize)]
pub struct ElasticEvent {
    /// Sample address in the clip's audio source.
    pub source: Samples,
    /// Position on the current edit timeline.
    pub at: Samples,
}

pub fn elastic_events(s: &Session, clip: &Clip) -> Option<Vec<ElasticEvent>> {
    let ClipContent::Audio { source, offset } = clip.content else { return None };
    let analysis = read(s, clip.id, source)?;
    Some(
        analysis
            .markers
            .into_iter()
            .filter(|marker| *marker >= offset)
            .map(|marker| ElasticEvent { source: marker, at: clip.start.saturating_add(to_samples((marker - offset) as f64 * ratio(clip))) })
            .filter(|event| clip.range().contains(event.at))
            .collect(),
    )
}

fn selected<'a>(e: &'a Engine, p: &Value, command: &str) -> Result<&'a Clip> {
    let ids = clip_ids_param(e, p);
    let [id] = ids.as_slice() else { return Err(bad(command, "select one audio clip to analyze")) };
    e.session().find_clip(*id).map(|(_, clip)| clip).filter(|clip| clip.is_audio()).ok_or_else(|| bad(command, "select one audio clip to analyze"))
}

pub(super) fn query(e: &mut Engine, p: &Value) -> Result<Value> {
    let clip = selected(e, p, QUERY)?;
    Ok(json!({"events": elastic_events(e.session(), clip)}))
}

pub(super) fn analyze(e: &mut Engine, p: &Value) -> Result<Value> {
    let clip = selected(e, p, ANALYZE)?;
    let ClipContent::Audio { source, offset } = clip.content else { return Err(bad(ANALYZE, "select one audio clip to analyze")) };
    let id = clip.id;
    let audio = e.session().pool.get(source).ok_or_else(|| bad(ANALYZE, "the clip's audio is unavailable"))?;
    let rate = e.session().sample_rate.hz() as usize;
    let factor = rate.div_ceil(ANALYSIS_RATE).max(1);
    let analysis_rate = rate as f32 / factor as f32;
    let start = usize::try_from(offset).map_err(|_| bad(ANALYZE, "the clip's source offset is invalid"))?;
    let length = (clip.length as f64 / ratio(clip)).ceil() as usize;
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
    let mut markers: Vec<_> = soundcraft_dsp::offline::detect_transients(&channels, analysis_rate, 0.5)
        .into_iter()
        .filter(|at| at.saturating_add((analysis_rate * 0.005) as usize) >= padding)
        .map(|at| start + at.saturating_sub(padding) * factor)
        .filter(|at| *at < end)
        .map(|at| at as Samples)
        .take(MAX_MARKERS)
        .collect();
    markers.sort_unstable();
    markers.dedup();
    let analysis = Analysis { source, sample_rate: rate as u32, markers };
    save(e.session_mut(), id, &analysis, ANALYZE)?;
    Ok(json!({"count": analysis.markers.len()}))
}

pub(super) fn edit(e: &mut Engine, p: &Value) -> Result<Value> {
    let clip = selected(e, p, EDIT)?;
    if clip.edit_locked || clip.time_locked {
        return Err(bad(EDIT, format!("unlock `{}` to edit its analysis markers", clip.name)));
    }
    let ClipContent::Audio { source, offset } = clip.content else { return Err(bad(EDIT, "select one audio clip to analyze")) };
    let id = clip.id;
    let mut analysis = read(e.session(), id, source).ok_or_else(|| bad(EDIT, "analyze the clip before editing its events"))?;
    if let Some(marker) = p.get("source") {
        let marker = marker.as_i64().ok_or_else(|| bad(EDIT, "`source` must be a source sample address"))?;
        let index = analysis.markers.binary_search(&marker).map_err(|_| bad(EDIT, "the analysis event was not found"))?;
        analysis.markers.remove(index);
    }
    if let Some(at) = position_param(e, EDIT, p, "at")? {
        if !clip.range().contains(at) {
            return Err(bad(EDIT, "place the analysis event inside the clip"));
        }
        let marker = offset.saturating_add(to_samples((at - clip.start) as f64 / ratio(clip)));
        if let Err(index) = analysis.markers.binary_search(&marker) {
            if analysis.markers.len() == MAX_MARKERS {
                return Err(bad(EDIT, "the clip analysis has reached its marker limit"));
            }
            analysis.markers.insert(index, marker);
        }
    } else if p.get("source").is_none() {
        return Err(bad(EDIT, "choose an event to remove or a timeline position to add"));
    }
    save(e.session_mut(), id, &analysis, EDIT)?;
    Ok(json!({"count": analysis.markers.len()}))
}
