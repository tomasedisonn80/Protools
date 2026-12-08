//! Timed text associated with source audio. Search projects source times onto each clip's
//! current placement in the active playlists.

use serde::{Deserialize, Serialize};
use soundcraft_model::{Clip, ClipId, Session, SourceId, TrackId};
use soundcraft_time::Samples;
use std::collections::{BTreeMap, HashMap};

/// The input limit also keeps the escaped Paste command small enough for recovery journaling.
pub const MAX_TRANSCRIPT_INPUT: usize = 24 * 1024;
pub const MAX_TRANSCRIPT_RESULTS: usize = 500;
#[path = "transcript/speech.rs"]
pub mod speech;

const MAX_SOURCE_TRANSCRIPT: usize = 256 * 1024;

#[derive(Serialize, Deserialize)]
struct Word {
    start: f64,
    end: f64,
    text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    speaker: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    channel: Option<u16>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Hit {
    pub clip: ClipId,
    pub track: TrackId,
    pub word: usize,
    pub at: Samples,
    pub text: String,
    pub clip_name: String,
    /// One-based channel number for an independently analyzed source channel.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel: Option<u16>,
}

#[derive(Clone, Copy)]
struct Projection {
    source: SourceId,
    first: f64,
    last: f64,
    rate: f64,
}

impl Projection {
    fn from_clip(s: &Session, clip: &Clip) -> Option<Self> {
        let source = clip.source().filter(|_| clip.is_audio())?;
        let sample_rate = s.sample_rate.as_f64();
        let rate = sample_rate * clip.stretch;
        if !rate.is_finite() || rate <= 0.0 || clip.length <= 0 {
            return None;
        }
        let first = clip.source_offset() as f64 / sample_rate;
        Some(Self { source, first, last: first + clip.length as f64 / rate, rate })
    }

    fn at(self, clip: &Clip, word: &Word) -> Option<Samples> {
        if word.start >= self.last || word.end <= self.first || word.start >= word.end {
            return None;
        }
        let relative = soundcraft_time::to_samples((word.start.max(self.first) - self.first) * self.rate).clamp(0, clip.length - 1);
        Some(clip.start.saturating_add(relative).max(0))
    }
}

pub fn import_target(s: &Session) -> Option<ClipId> {
    let mut selected = s.edit.selected_clips.iter().copied().filter(|id| active_audio(s, *id).is_some());
    let clip = selected.next()?;
    selected.next().is_none().then_some(clip)
}

fn active_audio(s: &Session, clip: ClipId) -> Option<(TrackId, &Clip)> {
    s.tracks.iter().find_map(|track| track.clips().iter().find(|c| c.id == clip && c.is_audio()).map(|c| (track.id, c)))
}

fn prefix(source: SourceId) -> String {
    format!("transcript.source.{}=", source.0)
}

pub fn auto_track(s: &Session, track: TrackId) -> bool {
    s.edit.flag(&format!("transcript.auto_track.{}", track.0))
}

pub(crate) fn set_auto_track(s: &mut Session, track: TrackId, enabled: bool) {
    s.edit.set_flag(&format!("transcript.auto_track.{}", track.0), enabled);
}

fn track_prefix(track: TrackId, source: SourceId) -> String {
    format!("transcript.track.{}.source.{}=", track.0, source.0)
}

fn words(s: &Session, source: SourceId) -> Vec<Word> {
    read_words(s, &prefix(source))
}

fn read_words(s: &Session, prefix: &str) -> Vec<Word> {
    s.edit
        .flags
        .range(prefix.to_owned()..)
        .next()
        .and_then(|flag| flag.strip_prefix(prefix))
        .filter(|data| data.len() <= MAX_SOURCE_TRANSCRIPT)
        .and_then(|data| serde_json::from_str(data).ok())
        .unwrap_or_default()
}

fn word_overlaps(projection: Projection, word: &Word) -> bool {
    word.start < projection.last && word.end > projection.first
}

fn track_has_words(s: &Session, track: TrackId, projection: Projection) -> bool {
    read_words(s, &track_prefix(track, projection.source)).iter().any(|word| word_overlaps(projection, word))
}

fn visible_key(s: &Session, track: TrackId, projection: Projection) -> String {
    if track_has_words(s, track, projection) { track_prefix(track, projection.source) } else { prefix(projection.source) }
}

pub fn auto_eligible(s: &Session, track: TrackId, clip: &Clip) -> bool {
    auto_track(s, track)
        && Projection::from_clip(s, clip).is_some_and(|projection| {
            !track_has_words(s, track, projection) && !words(s, projection.source).iter().any(|word| word_overlaps(projection, word))
        })
}

pub(crate) fn attach_automatic(s: &mut Session, track: TrackId, id: ClipId, input: &str) -> Result<usize, String> {
    let (owner, clip) = active_audio(s, id).ok_or("The automatic transcription clip is no longer active.")?;
    if owner != track || !auto_eligible(s, track, clip) {
        return Err("The track or its transcript changed during automatic transcription.".into());
    }
    let projection = attachment_projection(s, id)?;
    let added = parse_attachment(s, projection, input)?;
    replace_span(s, projection, &track_prefix(track, projection.source), added)
}

fn parse_line(line: &str, projection: Projection, sr: f64) -> Option<Word> {
    let mut fields = line.splitn(4, '\t');
    let start = fields.next()?.trim().parse::<u64>().ok()?;
    let end = fields.next()?.trim().parse::<u64>().ok()?;
    let text = fields.next()?.trim();
    let speaker = fields.next().map(str::trim).filter(|name| !name.is_empty());
    if speaker.is_some_and(|name| name.len() > 80 || name.chars().any(char::is_control)) {
        return None;
    }
    if start >= end || text.is_empty() || text.len() > 256 || text.chars().any(char::is_control) {
        return None;
    }
    let source_at = |ms: u64| projection.first + (ms as f64 * sr / 1000.0) / projection.rate;
    let end = source_at(end);
    // Allow one sample for the millisecond-to-sample boundary conversion.
    if end > projection.last + 1.0 / projection.rate {
        return None;
    }
    let start = source_at(start);
    (start >= 0.0 && start < projection.last).then(|| Word {
        start,
        end: end.min(projection.last),
        text: text.to_owned(),
        speaker: speaker.map(str::to_owned),
        channel: None,
    })
}

pub(crate) fn attach(s: &mut Session, id: ClipId, input: &str) -> Result<usize, String> {
    let (track, projection) = attachment_target(s, id)?;
    let added = parse_attachment(s, projection, input)?;
    replace_span(s, projection, &visible_key(s, track, projection), added)
}

fn parse_attachment(s: &Session, projection: Projection, input: &str) -> Result<Vec<Word>, String> {
    if input.len() > MAX_TRANSCRIPT_INPUT {
        return Err("Paste at most 24 KiB of timed text at once.".into());
    }
    let added = parse_words(input, projection, s.sample_rate.as_f64(), None)?;
    if added.is_empty() {
        return Err("Paste at least one line of timed text.".into());
    }
    Ok(added)
}

pub(crate) fn attach_channels(s: &mut Session, id: ClipId, channels: &[&str]) -> Result<usize, String> {
    let (track, projection) = attachment_target(s, id)?;
    let width = usize::from(s.source(projection.source).ok_or("The clip's source is missing.")?.channels);
    if width < 2 || channels.len() != width {
        return Err("Provide timed text for each channel in source order, including empty channels.".into());
    }
    if channels.iter().map(|data| data.len()).sum::<usize>() > MAX_TRANSCRIPT_INPUT {
        return Err("The channel transcripts exceed 24 KiB. Transcribe a shorter clip.".into());
    }
    let mut added = Vec::new();
    for (index, data) in channels.iter().enumerate() {
        let channel = u16::try_from(index + 1).map_err(|_| "The source has too many channels.")?;
        added.extend(parse_words(data, projection, s.sample_rate.as_f64(), Some(channel))?);
    }
    if added.is_empty() {
        return Err("No speech was recognized in any channel.".into());
    }
    replace_span(s, projection, &visible_key(s, track, projection), added)
}

fn attachment_projection(s: &Session, id: ClipId) -> Result<Projection, String> {
    attachment_target(s, id).map(|(_, projection)| projection)
}

fn attachment_target(s: &Session, id: ClipId) -> Result<(TrackId, Projection), String> {
    let (track, clip) = active_audio(s, id).ok_or("Select an audio clip on the active playlist.")?;
    Projection::from_clip(s, clip).map(|projection| (track, projection)).ok_or_else(|| "The clip has no timed audio source.".to_owned())
}

fn parse_words(input: &str, projection: Projection, sample_rate: f64, channel: Option<u16>) -> Result<Vec<Word>, String> {
    if input.chars().any(|c| c.is_control() && !matches!(c, '\t' | '\n' | '\r')) {
        return Err("Timed text contains an unsupported control character.".into());
    }
    let mut added = Vec::new();
    for (index, line) in input.lines().enumerate().filter(|(_, line)| !line.trim().is_empty()) {
        let mut word = parse_line(line, projection, sample_rate)
            .ok_or_else(|| format!("Line {} needs tab-separated start and end milliseconds within the clip, followed by text.", index + 1))?;
        word.channel = channel;
        added.push(word);
    }
    Ok(added)
}

fn replace_span(s: &mut Session, projection: Projection, key: &str, added: Vec<Word>) -> Result<usize, String> {
    let count = added.len();
    let mut saved = read_words(s, key);
    // A corrected transcript replaces the text for this source span. Other portions of the same
    // source can be transcribed independently.
    saved.retain(|word| word.start < projection.first || word.start >= projection.last);
    saved.extend(added);
    saved.sort_by(|a, b| a.start.total_cmp(&b.start).then(a.end.total_cmp(&b.end)).then(a.channel.cmp(&b.channel)));
    store_words(s, key, &saved)?;
    Ok(count)
}

fn store_words(s: &mut Session, key: &str, saved: &[Word]) -> Result<(), String> {
    let encoded = serde_json::to_string(saved).map_err(|error| error.to_string())?;
    if encoded.len() > MAX_SOURCE_TRANSCRIPT {
        return Err("This source has reached its timed transcript limit.".into());
    }
    s.edit.flags.retain(|flag| !flag.starts_with(key));
    s.edit.flags.insert(key.to_owned() + &encoded);
    Ok(())
}

/// Correct the text only. A stale selection cannot overwrite an occurrence with different text.
pub(crate) fn correct(s: &mut Session, id: ClipId, index: usize, expected: &str, replacement: &str) -> Result<String, String> {
    let replacement = replacement.trim();
    if replacement.is_empty() || replacement.len() > 256 || replacement.chars().any(char::is_control) {
        return Err("Enter nonempty replacement text of at most 256 bytes, without control characters.".into());
    }
    let (track, clip) = active_audio(s, id).ok_or("Select an audio clip on the active playlist.")?;
    let projection = Projection::from_clip(s, clip).ok_or("The clip has no timed audio source.")?;
    let key = visible_key(s, track, projection);
    let mut saved = read_words(s, &key);
    let word = saved.get_mut(index).filter(|word| projection.at(clip, word).is_some()).ok_or("This occurrence is no longer in the active clip.")?;
    if word.text != expected {
        return Err("The transcript changed. Select the occurrence again before correcting it.".into());
    }
    if word.text != replacement {
        word.text = replacement.to_owned();
        store_words(s, &key, &saved)?;
    }
    Ok(replacement.to_owned())
}

pub const MAX_PHRASE_WORDS: usize = 32;

fn phrase(s: &Session, id: ClipId, first: usize, count: usize) -> Option<(&Clip, soundcraft_time::Range, String)> {
    if !(1..=MAX_PHRASE_WORDS).contains(&count) {
        return None;
    }
    let (track, clip) = active_audio(s, id)?;
    let projection = Projection::from_clip(s, clip)?;
    let words = read_words(s, &visible_key(s, track, projection));
    let channel = words.get(first)?.channel;
    let selected: Vec<_> = words[first..].iter().filter(|word| word.channel == channel).take(count).collect();
    if selected.len() != count || !selected.iter().all(|word| projection.at(clip, word).is_some()) {
        return None;
    }
    let start = projection.at(clip, selected.first()?)?;
    let end = selected.iter().map(|word| word.end).max_by(f64::total_cmp)?.min(projection.last);
    let relative_end = soundcraft_time::to_samples((end - projection.first) * projection.rate).clamp(0, clip.length);
    let range = soundcraft_time::Range::new(start, clip.start.saturating_add(relative_end));
    (!range.is_empty()).then(|| (clip, range, selected.iter().map(|word| word.text.as_str()).collect::<Vec<_>>().join(" ")))
}

pub fn phrase_text(s: &Session, id: ClipId, first: usize, count: usize) -> Option<String> {
    phrase(s, id, first, count).map(|(_, _, text)| text)
}

pub(crate) fn spot_phrase(
    s: &mut Session,
    id: ClipId,
    first: usize,
    count: usize,
    expected: &str,
    track: TrackId,
    at: Samples,
) -> Result<ClipId, String> {
    let (original, range, text) = phrase(s, id, first, count).ok_or("Choose consecutive transcript words within the source clip.")?;
    if text != expected {
        return Err("The transcript changed. Select the phrase again before spotting it.".into());
    }
    let destination = s
        .track(track)
        .filter(|track| track.kind == soundcraft_model::TrackKind::Audio && track.playlist().is_some())
        .ok_or("Choose an audio destination track.")?;
    let end = at.checked_add(range.len()).filter(|&end| end <= soundcraft_time::MAX_POSITION);
    let end = end.filter(|_| at >= 0).ok_or("The phrase does not fit at that timeline position.")?;
    let target = soundcraft_time::Range::new(at, end);
    if destination.clips().iter().any(|clip| clip.range().intersect(&target).is_some()) {
        return Err("Choose an empty range on the destination track. The phrase will not overwrite clips.".into());
    }
    let mut placed =
        crate::edit::clip_slice_with_fades(original, range, crate::edit::TimeCtx::of(s)).ok_or("The phrase has no usable source audio range.")?;
    placed.id = s.new_clip_id();
    placed.start = at;
    placed.group = None;
    placed.loop_id = None;
    placed.edit_locked = false;
    placed.time_locked = false;
    let id = placed.id;
    crate::edit::place_clip(s, track, placed);
    Ok(id)
}

#[derive(Clone, Copy)]
pub(crate) enum Boundary {
    Sentence,
    Speaker,
}

/// Use the next word's onset. A sentence ends in punctuation and a speaker transition requires
/// both adjacent labels to be known. Neither rule infers missing annotations.
pub(crate) fn separate(s: &mut Session, tracks: &[TrackId], range: soundcraft_time::Range, mode: Boundary) -> usize {
    let mut sources = HashMap::new();
    let mut count = 0;
    for &track in tracks {
        let Some(destination) = s.track(track) else { continue };
        let mut points = HashMap::new();
        for clip in destination.clips().iter().filter(|clip| !crate::edit::locked(clip) && clip.range().intersect(&range).is_some()) {
            let Some(projection) = Projection::from_clip(s, clip) else { continue };
            let key = visible_key(s, track, projection);
            let words = sources.entry(key.clone()).or_insert_with(|| read_words(s, &key));
            let mut boundaries = Vec::new();
            let mut previous_by_channel = HashMap::new();
            for next in words.iter() {
                let Some(previous) = previous_by_channel.insert(next.channel, next) else { continue };
                let eligible = match mode {
                    Boundary::Sentence => {
                        previous.text.trim_end_matches(['"', '\'', '”', '’', ')', ']', '»']).ends_with(['.', '?', '!', '。', '？', '！', '…'])
                    }
                    Boundary::Speaker => matches!((&previous.speaker, &next.speaker), (Some(a), Some(b)) if a != b),
                };
                if eligible
                    && let Some(at) = projection.at(clip, next)
                    && at > range.start
                    && at < range.end
                    && at > clip.start
                    && at < clip.end()
                {
                    boundaries.push(at);
                }
            }
            if !boundaries.is_empty() {
                boundaries.sort_unstable();
                boundaries.dedup();
                points.insert(clip.id, boundaries);
            }
        }
        if !points.is_empty() {
            count += crate::edit::separate_transcript_points(s, track, &points);
        }
    }
    count
}

/// Case-insensitive search of active playlists, returning the first 500 timeline occurrences.
pub fn search(s: &Session, query: &str) -> Vec<Hit> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return Vec::new();
    }
    let mut sources = HashMap::<String, Vec<(usize, Word)>>::new();
    let mut hits = BTreeMap::new();
    for (track, clip) in s.tracks.iter().flat_map(|track| track.clips().iter().map(move |clip| (track.id, clip))) {
        let Some(projection) = Projection::from_clip(s, clip) else { continue };
        let key = visible_key(s, track, projection);
        let matches = sources
            .entry(key.clone())
            .or_insert_with(|| read_words(s, &key).into_iter().enumerate().filter(|(_, word)| word.text.to_lowercase().contains(&query)).collect());
        for (index, word) in matches {
            let Some(at) = projection.at(clip, word) else { continue };
            let key = (at, clip.id.0, *index);
            if hits.len() == MAX_TRANSCRIPT_RESULTS && hits.last_key_value().is_some_and(|(last, _)| *last < key) {
                continue;
            }
            hits.insert(
                key,
                Hit { track, clip: clip.id, word: *index, at, text: word.text.clone(), clip_name: clip.name.clone(), channel: word.channel },
            );
            if hits.len() > MAX_TRANSCRIPT_RESULTS {
                hits.pop_last();
            }
        }
    }
    hits.into_values().collect()
}

/// Re-resolve a result rather than relying on the position from an earlier search.
pub(crate) fn locate(s: &Session, id: ClipId, index: usize) -> Option<(TrackId, Samples)> {
    let (track, clip) = active_audio(s, id)?;
    let projection = Projection::from_clip(s, clip)?;
    let words = read_words(s, &visible_key(s, track, projection));
    Some((track, projection.at(clip, words.get(index)?)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use soundcraft_model::{ChannelFormat, FileFormat, TrackKind};

    #[test]
    fn automatic_transcript_stays_on_the_enabled_track_even_when_audio_is_shared() {
        let mut session = Session::new("Separate transcript scopes", soundcraft_time::SampleRate::new(16_000).unwrap());
        let dialogue = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Dialogue"));
        let guide = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Guide"));
        let source = crate::io::add_source(
            &mut session,
            "Generated audio",
            craft_audio::AudioBuffer { sample_rate: 16_000, channels: vec![vec![0.25; 16_000]] },
            None,
            FileFormat::Wav,
        );
        let clip = session.new_clip_id();
        crate::edit::place_clip(&mut session, dialogue, Clip::audio(clip, "Dialogue", source, 0, 13_000, 16_000));
        let copy = session.new_clip_id();
        crate::edit::place_clip(&mut session, guide, Clip::audio(copy, "Guide", source, 0, 50_000, 16_000));
        set_auto_track(&mut session, dialogue, true);
        assert!(attach_automatic(&mut session, guide, copy, "100\t300\thello").is_err());
        attach_automatic(&mut session, dialogue, clip, "100\t300\thello.\n400\t600\tagain").unwrap();
        assert!(attach_automatic(&mut session, dialogue, clip, "100\t300\treplacement").is_err());
        set_auto_track(&mut session, dialogue, false);
        let hits = search(&session, "hello");
        assert_eq!(hits.len(), 1);
        assert_eq!((hits[0].track, hits[0].clip), (dialogue, clip));
        assert_eq!(locate(&session, clip, 0), Some((dialogue, 14_600)));
        assert_eq!(phrase_text(&session, clip, 0, 2).as_deref(), Some("hello. again"));
        correct(&mut session, clip, 1, "again", "twice").unwrap();
        let saved = session.to_json().unwrap();
        let mut opened = Session::from_json(&saved).unwrap();
        assert!(!auto_track(&opened, dialogue));
        assert_eq!(search(&opened, "twice")[0].clip, clip);
        assert_eq!(separate(&mut opened, &[dialogue, guide], soundcraft_time::Range::new(0, 80_000), Boundary::Sentence), 1);
        assert_eq!(opened.track(guide).unwrap().clips().len(), 1);
        assert_eq!(search(&opened, "twice").len(), 1);
    }

    #[test]
    fn channel_transcripts_commit_atomically_and_keep_phrase_and_boundary_neighbors_on_the_same_channel() {
        let mut engine = crate::Engine::default();
        let s = engine.session_mut();
        let track = s.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Field"));
        let source = crate::io::add_source(
            s,
            "Two channels",
            craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.2; 4800], vec![0.3; 4800]] },
            None,
            FileFormat::Wav,
        );
        let id = s.new_clip_id();
        crate::edit::place_clip(s, track, Clip::audio(id, "Field recording", source, 0, 0, 4800));
        let initial = engine.session().to_json().unwrap();
        for invalid in [
            json!({"clip":id,"channels":["10\t20\tLeft."]}),
            json!({"clip":id,"channels":["10\t20\tLeft.","invalid timed word"]}),
            json!({"clip":id,"channels":["",""]}),
        ] {
            assert!(engine.execute("transcript.attach_channels", &invalid).is_err());
            assert!(initial == engine.session().to_json().unwrap());
        }

        engine
            .execute(
                "transcript.attach_channels",
                &json!({
                    "clip":id,"channels":["10\t20\tLeft.\n70\t80\tAgain","30\t40\tRight"]
                }),
            )
            .unwrap();
        let left = search(engine.session(), "Left").pop().unwrap();
        let right = search(engine.session(), "Right").pop().unwrap();
        assert_eq!((left.channel, right.channel), (Some(1), Some(2)));
        assert_eq!(phrase_text(engine.session(), id, left.word, 2).as_deref(), Some("Left. Again"));
        assert!(phrase_text(engine.session(), id, right.word, 2).is_none());
        engine.execute("transcript.correct", &json!({"clip":id,"word":right.word,"expected":"Right","text":"Second"})).unwrap();
        assert_eq!(search(engine.session(), "Second")[0].channel, Some(2));

        let (bundle, _) = crate::io::session_bundle(engine.session()).unwrap();
        let mut reopened = crate::Engine::default();
        assert!(crate::io::open_session_bytes(&mut reopened, "Channels.scraftz", &bundle).unwrap().is_empty());
        assert_eq!(search(reopened.session(), "Second")[0].channel, Some(2));
        assert_eq!(reopened.session().sources.len(), 1);

        let split = engine.execute("transcript.separate", &json!({"tracks":[track],"start":0,"end":4800,"mode":"sentence"})).unwrap();
        assert_eq!(split["splits"], 1);
        let clips = engine.session().track(track).unwrap().clips();
        assert_eq!(clips.iter().map(|clip| clip.start).collect::<Vec<_>>(), [0, 3360]);
        assert!(clips.iter().all(|clip| clip.source() == Some(source)));
    }

    #[test]
    fn transcript_word_correction_preserves_both_endpoints_and_original_audio_on_reopen() {
        let mut engine = crate::Engine::default();
        let session = engine.session_mut();
        let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Dialogue"));
        let pcm: Vec<_> = (0..48_000).map(|i| (i as f32 * 0.02).sin() * 0.25).collect();
        let source = crate::io::add_source(
            session,
            "Dialogue",
            craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![pcm.clone()] },
            None,
            FileFormat::Wav,
        );
        let clip = Clip::audio(session.new_clip_id(), "Line read", source, 480, 960, 24_000);
        let id = clip.id.0;
        crate::edit::place_clip(session, track, clip.clone());
        engine.execute("transcript.attach", &json!({"clip":id,"tsv":"5\t20\tdraft\n25\t38\tfollow"})).unwrap();
        let before = words(engine.session(), source);
        assert!(engine.execute("transcript.correct", &json!({"clip":id,"word":0,"expected":"stale","text":"wrong"})).is_err());
        engine.execute("transcript.correct", &json!({"clip":id,"word":0,"expected":"draft","text":"final"})).unwrap();
        assert!(search(engine.session(), "draft").is_empty());
        assert_eq!(search(engine.session(), "final").len(), 1);
        engine.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(search(engine.session(), "draft").len(), 1);
        engine.execute("edit.redo", &json!({})).unwrap();

        let (bundle, _) = crate::io::session_bundle(engine.session()).unwrap();
        let mut reopened = crate::Engine::default();
        assert!(crate::io::open_session_bytes(&mut reopened, "Transcript.scraftz", &bundle).unwrap().is_empty());
        let s = reopened.session();
        let after = words(s, source);
        assert_eq!(
            after.iter().map(|word| (word.start, word.end)).collect::<Vec<_>>(),
            before.iter().map(|word| (word.start, word.end)).collect::<Vec<_>>()
        );
        assert_eq!(after[1].text, before[1].text);
        assert_eq!(search(s, "final").len(), 1);
        assert_eq!(s.find_clip(clip.id).unwrap().1, &clip);
        assert_eq!(s.pool.get(source).unwrap().buffer.channels[0], pcm);
    }
}
