//! Editing algorithms on playlists, independent of the command layer.
//!
//! Model rules: clips on a playlist are sorted and do not overlap, except where two clips
//! overlap exactly over a crossfade (the earlier clip fades out while the later fades in).
//! Placing a clip overwrites whatever is under it (like the incumbent's Slip mode); Shuffle
//! mode also ripples later clips.

use soundcraft_model::{AutoParam, AutomationPoint, Clip, ClipContent, ClipId, Fade, FadeShape, Playlist, Session, Track, TrackId, clip_gain};
use soundcraft_time::{Range, SampleRate, Samples, TempoMap};
use std::collections::{BTreeSet, HashMap, HashSet};

pub(crate) mod group_fade;
pub use group_fade::{GroupCrossfadePreview, preview_group_crossfade};
pub(crate) mod playlist_cycle;
mod split_fades;

/// Edit-state flag: the Edit cursor and selections snap to the grid in Shuffle, Slip and Spot.
pub const SNAP_TO_GRID: &str = "edit.snap_to_grid";
/// Edit-state flag: Shuffle mode can't be chosen.
pub const SHUFFLE_LOCK: &str = "edit.shuffle_lock";
/// Edit-state flag: the Grid mode last used was Relative, so choosing Grid again picks it.
pub const RELATIVE_GRID: &str = "edit.relative_grid";
/// Edit-state flag: a clip completely covered by an edit moves to an alternate playlist instead of
/// disappearing with the material it replaced.
pub const PRESERVE_OVERLAP_EDIT: &str = "options.overlap_to_playlist_editing";
/// The same preservation for a recorded pass covering a complete existing clip.
pub const PRESERVE_OVERLAP_RECORD: &str = "options.overlap_to_playlist_recording";

pub(crate) fn elastic_key(id: ClipId, field: &str) -> String {
    format!("elastic.{}.{field}", id.0)
}

/// Whether an audio clip has non-neutral varispeed or a rendered elastic warp.
pub fn clip_has_elastic_processing(s: &Session, clip: &Clip) -> bool {
    let active = |ratio: f64| ratio.is_finite() && ratio > 0.0 && ratio != 1.0;
    clip.is_audio()
        && (active(clip.stretch)
            || s.edit.values.get(&elastic_key(clip.id, "ratio")).copied().is_some_and(active)
            || crate::cmd::clip_warp::has_rendered_warp(s, clip.id))
}

pub(crate) fn clip_needs_elastic_resolution(s: &Session, clip: &Clip) -> bool {
    clip.is_audio() && (clip_has_elastic_processing(s, clip) || s.edit.values.contains_key(&elastic_key(clip.id, "src")))
}

/// Whether disabling Elastic on a track has existing timing to keep or restore.
pub fn track_needs_elastic_resolution(s: &Session, track: &Track) -> bool {
    track.playlists.iter().flat_map(|playlist| &playlist.clips).any(|clip| clip_needs_elastic_resolution(s, clip))
}

/// Whether the current span of a rendered elastic clip exceeds full scale on any channel.
pub fn clip_has_elastic_render_over(s: &Session, clip: &Clip) -> bool {
    clip_has_elastic_render_over_with_peaks(s, clip, |audio| &audio.peaks)
}

/// Check a rendered edit using the caller's detailed waveform data when available.
pub fn clip_has_elastic_render_over_with_peaks<'a>(
    s: &'a Session,
    clip: &Clip,
    peaks: impl FnOnce(&'a soundcraft_model::SourceAudio) -> &'a [craft_audio::peaks::Peaks],
) -> bool {
    if soundcraft_model::elastic_playback::PlaybackPlan::for_clip(s, clip).is_some()
        || !s.edit.values.contains_key(&elastic_key(clip.id, "ratio")) && !crate::cmd::clip_warp::has_rendered_warp(s, clip.id)
    {
        return false;
    }
    let ClipContent::Audio { source, offset } = clip.content else { return false };
    let Some(audio) = s.pool.get(source) else { return false };
    let start = usize::try_from(offset.max(0)).unwrap_or(usize::MAX);
    let end = usize::try_from(offset.saturating_add(clip.length).max(0)).unwrap_or(usize::MAX);
    peaks(audio).iter().zip(&audio.buffer.channels).any(|(peaks, samples)| {
        let (low, high) = peaks.minmax(samples, start, end);
        low < -1.0 || high > 1.0
    })
}

/// Whether `track` sits inside `folder`, directly or through nested folders.
pub(crate) fn in_folder(s: &Session, track: TrackId, folder: TrackId) -> bool {
    folder_chain_contains(s, s.track(track).and_then(|track| track.folder), folder)
}

fn folder_chain_contains(s: &Session, mut current: Option<TrackId>, folder: TrackId) -> bool {
    // The depth cap guards against a cyclic folder chain in a hostile session file.
    for _ in 0..64 {
        match current {
            Some(parent) if parent == folder => return true,
            Some(parent) => current = s.track(parent).and_then(|track| track.folder),
            None => return false,
        }
    }
    false
}

/// Tracks contributing their active playlists to a closed folder's Edit overview.
pub fn folder_overview_tracks(s: &Session, folder: TrackId) -> impl Iterator<Item = &Track> {
    let closed = s.track(folder).is_some_and(|track| track.is_folder() && !track.folder_open && s.track_shown(track));
    closed
        .then_some(s.tracks.as_slice())
        .into_iter()
        .flatten()
        .filter(move |track| track.id != folder && !track.hidden && track.kind.has_playlist() && folder_chain_contains(s, track.folder, folder))
}

/// Context needed to split MIDI clips in musical time.
#[derive(Clone, Copy)]
pub struct TimeCtx<'a> {
    pub tempo: &'a TempoMap,
    pub sr: SampleRate,
}

impl<'a> TimeCtx<'a> {
    pub fn of(s: &'a Session) -> Self {
        TimeCtx { tempo: &s.tempo, sr: s.sample_rate }
    }
    fn ticks(&self, s: Samples) -> i64 {
        self.tempo.samples_to_ticks(s, self.sr)
    }
}

/// Split `clip` at absolute position `at` (strictly inside). Returns (left, right) where right gets `new_id`.
pub fn split_clip(clip: &Clip, at: Samples, new_id: ClipId, t: TimeCtx<'_>) -> Option<(Clip, Clip)> {
    if at <= clip.start || at >= clip.end() {
        return None;
    }
    let mut left = clip.clone();
    let mut right = clip.clone();
    right.id = new_id;
    left.trim_end_to(at);
    right.trim_start_to(at);
    left.fade_out = Fade::default();
    right.fade_in = Fade::default();
    if let (ClipContent::Midi { sequence: ls }, ClipContent::Midi { sequence: rs }) = (&mut left.content, &mut right.content) {
        let boundary = t.ticks(at) - t.ticks(clip.start);
        ls.notes.retain(|n| n.start < boundary);
        ls.ctrls.retain(|c| c.tick < boundary);
        ls.sysex.retain(|e| e.tick < boundary);
        rs.notes.retain(|n| n.start >= boundary);
        rs.ctrls.retain(|c| c.tick >= boundary);
        rs.sysex.retain(|e| e.tick >= boundary);
        for n in &mut rs.notes {
            n.start -= boundary;
        }
        for c in &mut rs.ctrls {
            c.tick -= boundary;
        }
        for e in &mut rs.sysex {
            e.tick -= boundary;
        }
    }
    Some((left, right))
}

/// Trim a MIDI clip's start: drop notes before the new start and re-anchor the rest.
fn rebase_midi_start(clip: &mut Clip, old_start: Samples, t: TimeCtx<'_>) {
    let delta = t.ticks(clip.start) - t.ticks(old_start);
    if let ClipContent::Midi { sequence } = &mut clip.content {
        rebase_midi_sequence(sequence, delta);
    }
}

pub(crate) fn rebase_midi_sequence(sequence: &mut soundcraft_midi::Sequence, delta: i64) {
    if delta == 0 {
        return;
    }
    sequence.notes.retain(|n| n.start >= delta);
    sequence.ctrls.retain(|c| c.tick >= delta);
    sequence.sysex.retain(|event| event.tick >= delta);
    for n in &mut sequence.notes {
        n.start -= delta;
    }
    for c in &mut sequence.ctrls {
        c.tick -= delta;
    }
    for event in &mut sequence.sysex {
        event.tick -= delta;
    }
}

/// Split every clip on a track's active playlist that spans `at`, except time- or edit-locked ones.
/// The piece before `at` keeps the clip's name. The piece after it is a new clip, and takes the next
/// name of the clip's Auto Rename scheme when it has one.
pub fn separate_at(s: &mut Session, track: TrackId, at: Samples) -> usize {
    separate_at_if(s, track, at, |_| true)
}

/// [`separate_at`], giving the piece after `at` the next Auto Rename name only when `auto_name`
/// returns true for it. Any other piece keeps the clip's name, and its scheme does not count up.
pub fn separate_at_if(s: &mut Session, track: TrackId, at: Samples, auto_name: impl Fn(&Clip) -> bool) -> usize {
    split_at(s, track, at, auto_name, true, None, false)
}

/// [`separate_at`], splitting time- and edit-locked clips too. For the Event time operations, which
/// move the whole timeline, locked clips included.
pub fn separate_all_at(s: &mut Session, track: TrackId, at: Samples) -> usize {
    split_at(s, track, at, |_| true, false, None, false)
}

/// Separate at the edit boundaries, optionally numbering ordinary clips made by this operation.
pub fn separate_at_edit(s: &mut Session, tracks: &[TrackId], points: &[Samples], number_pieces: bool) -> usize {
    separate_at_edit_with_fades(s, tracks, points, number_pieces, false)
}

/// Separate at the edit boundaries, optionally keeping the audible portions of intersected fades.
pub fn separate_at_edit_with_fades(s: &mut Session, tracks: &[TrackId], points: &[Samples], number_pieces: bool, preserve_fades: bool) -> usize {
    let mut numbering = number_pieces.then(|| SeparationNumbers {
        reserved: s.tracks.iter().flat_map(|t| &t.playlists).flat_map(|p| &p.clips).map(|c| c.name.clone()).collect(),
        next: HashMap::new(),
        bases: HashMap::new(),
    });
    let mut count = 0;
    for &track in tracks {
        for &at in points {
            count += split_at(s, track, at, |_| true, true, numbering.as_mut(), preserve_fades);
        }
    }
    count
}

struct SeparationNumbers {
    reserved: HashSet<String>,
    next: HashMap<String, usize>,
    /// Base labels of right pieces that might be split again at a later boundary.
    bases: HashMap<ClipId, String>,
}

impl SeparationNumbers {
    fn next_name(&mut self, base: &str) -> String {
        let next = self.next.entry(base.to_owned()).or_insert(1);
        loop {
            let name = format!("{base}-{next:02}");
            *next += 1;
            if self.reserved.insert(name.clone()) {
                return name;
            }
        }
    }

    fn number_split(&mut self, left: &mut Clip, right: &mut Clip) {
        let base = self.bases.remove(&left.id).unwrap_or_else(|| {
            let base = left.name.clone();
            left.name = self.next_name(&base);
            base
        });
        right.name = self.next_name(&base);
        self.bases.insert(right.id, base);
    }
}

fn split_at(
    s: &mut Session,
    track: TrackId,
    at: Samples,
    auto_name: impl Fn(&Clip) -> bool,
    skip_locked: bool,
    mut numbering: Option<&mut SeparationNumbers>,
    preserve_fades: bool,
) -> usize {
    let tc_tempo = s.tempo.clone();
    let sr = s.sample_rate;
    let t = TimeCtx { tempo: &tc_tempo, sr };
    let mut ids = Vec::new();
    let n_split = s.track(track).map_or(0, |tr| tr.clips().iter().filter(|c| at > c.start && at < c.end() && !(skip_locked && locked(c))).count());
    for _ in 0..n_split {
        ids.push(s.new_clip_id());
    }
    let mut schemes = std::mem::take(&mut s.auto_names);
    let Some(pl) = s.tracks.iter_mut().find(|t| t.id == track).and_then(|t| t.playlist_mut()) else {
        s.auto_names = schemes;
        return 0;
    };
    let mut out = Vec::with_capacity(pl.clips.len() + ids.len());
    let mut count = 0;
    for c in pl.clips.drain(..) {
        if at > c.start
            && at < c.end()
            && !(skip_locked && locked(&c))
            && let Some(id) = ids.pop()
            && let Some((mut l, mut r)) = split_clip(&c, at, id, t)
        {
            if preserve_fades {
                split_fades::preserve(&c, &mut l, &mut r);
            }
            if let Some(numbers) = numbering.as_deref_mut().filter(|_| r.auto_name.is_none()) {
                numbers.number_split(&mut l, &mut r);
            } else if auto_name(&r) {
                take_auto_name(&mut schemes, &mut r);
            }
            clip_gain::copy_bypass(&mut s.edit, c.id, r.id);
            out.push(l);
            out.push(r);
            count += 1;
            continue;
        }
        out.push(c);
    }
    pl.clips = out;
    pl.sort();
    s.auto_names = schemes;
    count
}

/// Split every clip on a track's active playlist at each of `points`, in one pass over the
/// playlist: [`separate_at_if`] once per point with `|_| false` (no piece takes an Auto Rename
/// name here), without rebuilding the playlist per point. Returns the number of splits.
/// `points` are sorted and deduplicated first, so the source offsets of stretched audio can differ
/// from per-point calls given in another order (each trim rounds its own adjustment).
pub fn separate_at_points(s: &mut Session, track: TrackId, points: &[Samples]) -> usize {
    let mut pts = points.to_vec();
    pts.sort_unstable();
    pts.dedup();
    separate_clip_points(s, track, |_| &pts, false)
}

/// Apply boundaries only to the clips whose transcripts supplied them. All point lists are sorted
/// and deduplicated by the caller.
pub(crate) fn separate_transcript_points(s: &mut Session, track: TrackId, points: &HashMap<ClipId, Vec<Samples>>) -> usize {
    separate_clip_points(s, track, |id| points.get(&id).map_or(&[], Vec::as_slice), true)
}

fn separate_clip_points<'a>(s: &mut Session, track: TrackId, points: impl Fn(ClipId) -> &'a [Samples], preserve_fades: bool) -> usize {
    let tc_tempo = s.tempo.clone();
    let t = TimeCtx { tempo: &tc_tempo, sr: s.sample_rate };
    let split_range = |c: &Clip| {
        let pts = points(c.id);
        let (lo, hi) = (pts.partition_point(|p| *p <= c.start), pts.partition_point(|p| *p < c.end()));
        &pts[lo..hi.max(lo)]
    };
    let eligible = |c: &Clip| !preserve_fades || !locked(c);
    let n_split: usize = s.track(track).map_or(0, |tr| tr.clips().iter().filter(|c| eligible(c)).map(|c| split_range(c).len()).sum());
    if n_split == 0 {
        return 0;
    }
    let mut ids: Vec<ClipId> = (0..n_split).map(|_| s.new_clip_id()).collect();
    let Some(pl) = s.tracks.iter_mut().find(|t| t.id == track).and_then(|t| t.playlist_mut()) else { return 0 };
    let mut out = Vec::with_capacity(pl.clips.len() + n_split);
    let mut count = 0;
    for c in pl.clips.drain(..) {
        let original = c.id;
        let boundaries = if eligible(&c) { split_range(&c) } else { &[] };
        let mut rest = c;
        for p in boundaries {
            let Some(id) = ids.pop() else { break };
            match split_clip(&rest, *p, id, t) {
                Some((mut l, mut r)) => {
                    if preserve_fades {
                        split_fades::preserve(&rest, &mut l, &mut r);
                    }
                    clip_gain::copy_bypass(&mut s.edit, original, r.id);
                    out.push(l);
                    rest = r;
                    count += 1;
                }
                None => break,
            }
        }
        out.push(rest);
    }
    pl.clips = out;
    pl.sort();
    count
}

/// Gives `c` the next name of its Auto Rename scheme, when it has one, and counts the scheme up.
fn take_auto_name(schemes: &mut std::collections::BTreeMap<u64, soundcraft_model::AutoName>, c: &mut Clip) {
    if let Some(scheme) = c.auto_name.and_then(|k| schemes.get_mut(&k)) {
        c.name = crate::io::StripNames::from(&*scheme).clip_name(0);
        scheme.number = scheme.number.saturating_add(1);
    }
}

/// Gives each clip on a track's active playlist whose id is not in `old`, and for which `auto_name`
/// returns true, the next name of its Auto Rename scheme, in time order. Pieces cut with
/// [`separate_at_if`] and `|_| false` take their names here once the caller has removed the ones it
/// does not keep.
pub fn auto_name_new_clips(s: &mut Session, track: TrackId, old: &HashSet<ClipId>, auto_name: impl Fn(&Clip) -> bool) {
    let mut schemes = std::mem::take(&mut s.auto_names);
    if let Some(pl) = s.track_mut(track).and_then(|t| t.playlist_mut()) {
        let mut new: Vec<&mut Clip> = pl.clips.iter_mut().filter(|c| !old.contains(&c.id) && auto_name(c)).collect();
        new.sort_by_key(|c| (c.start, c.id.0));
        for c in new {
            take_auto_name(&mut schemes, c);
        }
    }
    s.auto_names = schemes;
}

/// Remove material inside `range` on a track. Time- and edit-locked clips stay whole: they are
/// neither split at the range's edges nor removed, so placing a clip over one overlaps it. In
/// Shuffle mode later clips move left, up to the first locked clip (see [`ripple`]); a locked clip
/// left inside the range holds everything after it in place. Returns the removed material as clips
/// positioned relative to `range.start`.
pub fn clear_range(s: &mut Session, track: TrackId, range: Range, shuffle: bool) -> Vec<Clip> {
    remove_range(s, track, range, shuffle, true)
}

/// [`clear_range`], splitting and removing time- and edit-locked clips too. For the Event time
/// operations, which cut the whole timeline, locked clips included.
pub fn clear_all_range(s: &mut Session, track: TrackId, range: Range, shuffle: bool) -> Vec<Clip> {
    remove_range(s, track, range, shuffle, false)
}

/// The selected spans of each originally visible top clip, indexed by playlist order.
/// A locked clip still shields the clips under it. Resolving the whole range before cutting
/// keeps a newly exposed clip from being cleared by the same edit.
pub(crate) fn front_layer_ranges(clips: &[Clip], range: Range) -> Vec<Vec<Range>> {
    let mut edges = Vec::new();
    for (i, clip) in clips.iter().enumerate() {
        if let Some(span) = clip.range().intersect(&range).filter(|span| !span.is_empty()) {
            edges.push((span.start, i, true));
            edges.push((span.end, i, false));
        }
    }
    edges.sort_unstable();
    let mut ranges = vec![Vec::<Range>::new(); clips.len()];
    let mut layers = BTreeSet::<usize>::new();
    let mut from = range.start;
    for (at, layer, enters) in edges {
        if at > from
            && let Some(&top) = layers.last()
            && !locked(&clips[top])
        {
            let spans = &mut ranges[top];
            if let Some(last) = spans.last_mut().filter(|last| last.end == from) {
                last.end = at;
            } else {
                spans.push(Range::new(from, at));
            }
        }
        if enters {
            layers.insert(layer);
        } else {
            layers.remove(&layer);
        }
        from = at;
    }
    ranges
}

/// Remove the planned visible portions in place, retaining playlist order as the layer order.
pub(crate) fn clear_front_layer(s: &mut Session, track: TrackId, ranges: Vec<Vec<Range>>) -> usize {
    let Some(playlist) = s.track_mut(track).and_then(Track::playlist_mut) else { return 0 };
    let clips = std::mem::take(&mut playlist.clips);
    let mut output = Vec::with_capacity(clips.len());
    let tempo = s.tempo.clone();
    let time = TimeCtx { tempo: &tempo, sr: s.sample_rate };
    let mut names = std::mem::take(&mut s.auto_names);
    let mut count = 0;
    for (clip, cuts) in clips.into_iter().zip(ranges) {
        let mut rest = Some(clip);
        for cut in cuts {
            let Some(mut clip) = rest.take() else { break };
            if cut.start > clip.start
                && let Some((left, mut right)) = split_clip(&clip, cut.start, s.new_clip_id(), time)
            {
                output.push(left);
                take_auto_name(&mut names, &mut right);
                clip = right;
            }
            if cut.end < clip.end()
                && let Some((_, mut right)) = split_clip(&clip, cut.end, s.new_clip_id(), time)
            {
                take_auto_name(&mut names, &mut right);
                rest = Some(right);
            }
            count += 1;
        }
        output.extend(rest);
    }
    s.auto_names = names;
    if let Some(playlist) = s.track_mut(track).and_then(Track::playlist_mut) {
        playlist.clips = output;
    }
    count
}

/// Whether a time- or edit-locked clip on `track` covers any of `range`.
pub fn holds_locked(s: &Session, track: TrackId, range: Range) -> bool {
    s.track(track).is_some_and(|t| t.clips().iter().any(|c| locked(c) && c.start < range.end && c.end() > range.start))
}

/// Why a consolidate is refused: it would replace a locked clip, whose material it has already
/// rendered, so keeping the clip whole would play it twice.
pub const LOCKED_IN_RANGE: &str = "the range holds a time- or edit-locked clip; unlock it first";

/// [`clear_range`] (`keep_locked`) or [`clear_all_range`].
fn remove_range(s: &mut Session, track: TrackId, range: Range, shuffle: bool, keep_locked: bool) -> Vec<Clip> {
    if range.is_empty() {
        return Vec::new();
    }
    let separate = if keep_locked { separate_at } else { separate_all_at };
    separate(s, track, range.start);
    separate(s, track, range.end);
    let Some(pl) = s.track_mut(track).and_then(|t| t.playlist_mut()) else { return Vec::new() };
    let mut removed = Vec::new();
    pl.clips.retain(|c| {
        if c.start >= range.start && c.end() <= range.end && !(keep_locked && locked(c)) {
            let mut r = c.clone();
            r.start -= range.start;
            removed.push(r);
            false
        } else {
            true
        }
    });
    // Like Shuffle's ripple, a locked clip still in the range keeps the clips after it where they are.
    if shuffle && !holds_locked(s, track, range) {
        let moved = ripple(s, track, range.end, -range.len());
        follow_automation(s, track, range.end, moved);
    }
    removed
}

/// Remove the clips `ids` from every track. In Shuffle the later clips on each track close the holes the movable
/// ones leave, as a Shuffle move lifts them (see [`lift_plan`]), so a crossfade partner keeps its material. Returns
/// how many clips went.
pub fn remove_clips(s: &mut Session, ids: &[ClipId], shuffle: bool) -> usize {
    let ids: HashSet<ClipId> = ids.iter().copied().collect();
    let mut n = 0;
    for track in s.tracks.iter().map(|t| t.id).collect::<Vec<_>>() {
        if shuffle {
            n += lift_all(s, track, &ids).len();
        }
        // Locked clips don't lift; they go without closing up, as everything does outside Shuffle.
        if let Some(pl) = s.track_mut(track).and_then(|t| t.playlist_mut()) {
            let before = pl.clips.len();
            pl.clips.retain(|c| !ids.contains(&c.id));
            n += before - pl.clips.len();
        }
    }
    n
}

/// Copy the material inside `range` (clips trimmed to the range), relative to `range.start`.
pub fn copy_range(s: &Session, track: TrackId, range: Range) -> Vec<Clip> {
    let t = TimeCtx::of(s);
    let Some(tr) = s.track(track) else { return Vec::new() };
    let mut out = Vec::new();
    for c in tr.clips() {
        let Some(mut part) = clip_intersection(c, range, t) else { continue };
        part.start -= range.start;
        out.push(part);
    }
    out
}

/// A clip trimmed to a timeline range, retaining its absolute position and source offsets.
pub(crate) fn clip_intersection(clip: &Clip, range: Range, time: TimeCtx<'_>) -> Option<Clip> {
    let intersection = clip.range().intersect(&range)?;
    let mut part = clip.clone();
    if intersection.start > part.start {
        part.trim_start_to(intersection.start);
        rebase_midi_start(&mut part, clip.start, time);
        part.fade_in = Fade::default();
    }
    if intersection.end < part.end() {
        part.trim_end_to(intersection.end);
        part.fade_out = Fade::default();
    }
    Some(part)
}

/// The occupied part of a clip, retaining any audible piece of a fade across the trim edge.
pub(crate) fn clip_slice_with_fades(clip: &Clip, r: Range, time: TimeCtx<'_>) -> Option<Clip> {
    let intersection = clip.range().intersect(&r)?;
    let mut part = clip.clone();
    if intersection.start > part.start {
        let (mut outside, mut inside) = split_clip(&part, intersection.start, part.id, time)?;
        split_fades::preserve(&part, &mut outside, &mut inside);
        part = inside;
    }
    if intersection.end < part.end() {
        let (mut inside, mut outside) = split_clip(&part, intersection.end, part.id, time)?;
        split_fades::preserve(&part, &mut inside, &mut outside);
        part = inside;
    }
    Some(part)
}

/// The material [`clear_range`] removes from `range`: [`copy_range`] without the time- and edit-locked
/// clips, which it keeps whole. Cut and the Move Selection commands carry this, so a move never leaves a
/// locked clip in place and also puts a copy of it elsewhere.
pub fn take_range(s: &Session, track: TrackId, range: Range) -> Vec<Clip> {
    copy_range(s, track, range).into_iter().filter(|c| !locked(c)).collect()
}

/// Merge the MIDI inside `range` into one clip covering the whole range, gaps included, as it
/// sounds (muted clips stay silent). Returns false for tracks that aren't MIDI or instrument tracks.
pub fn consolidate_midi(s: &mut Session, track: TrackId, range: Range) -> bool {
    let Some(name) = s.track(track).filter(|t| t.kind.is_midi()).map(|t| t.name.clone()) else { return false };
    let mut merged = soundcraft_midi::Sequence::default();
    {
        let t = TimeCtx::of(s);
        let base = t.ticks(range.start);
        for part in copy_range(s, track, range).into_iter().filter(|c| !c.muted) {
            let at = t.ticks(range.start.saturating_add(part.start)).saturating_sub(base);
            let len = t.ticks(range.start.saturating_add(part.end())).saturating_sub(base).saturating_sub(at);
            let ClipContent::Midi { sequence } = part.content else { continue };
            for mut n in sequence.notes.into_iter().filter(|n| (0..len).contains(&n.start)) {
                n.length = n.length.min(len - n.start);
                n.start += at;
                merged.notes.push(n);
            }
            for mut c in sequence.ctrls.into_iter().filter(|c| (0..len).contains(&c.tick)) {
                c.tick += at;
                merged.ctrls.push(c);
            }
            for mut e in sequence.sysex.into_iter().filter(|e| (0..len).contains(&e.tick)) {
                e.tick += at;
                merged.sysex.push(e);
            }
        }
    }
    merged.sort();
    let id = s.new_clip_id();
    place_clip(s, track, Clip::midi(id, name, range.start, range.len(), merged));
    true
}

/// Insert `clips` (positions relative to 0) at `at`. Overwrites what's underneath unless
/// `shuffle`, which first makes room for `length` (see [`make_room`], whose refusal it returns).
pub fn paste(s: &mut Session, track: TrackId, at: Samples, clips: &[Clip], length: Samples, shuffle: bool) -> Result<Vec<ClipId>, &'static str> {
    let length = length.max(clips.iter().map(Clip::end).max().unwrap_or(0));
    if shuffle {
        make_room(s, track, at, length)?;
    }
    let mut ids = Vec::new();
    let mut placed = Vec::new();
    for c in clips {
        let mut nc = c.clone();
        nc.id = s.new_clip_id();
        nc.start += at;
        ids.push(nc.id);
        placed.push((track, nc));
    }
    // Clear every destination first, so pasted clips that overlap (crossfades) keep each other.
    put_clips(s, placed);
    Ok(ids)
}

/// Place one clip, overwriting whatever it covers except time- and edit-locked clips, which it
/// overlaps (see [`clear_range`]).
pub fn place_clip(s: &mut Session, track: TrackId, clip: Clip) {
    place_clip_preserving(s, track, clip, PRESERVE_OVERLAP_EDIT);
}

/// [`place_clip`] for a recorded pass, which reads the recording preservation preference.
pub(crate) fn place_recorded_clip(s: &mut Session, track: TrackId, clip: Clip) {
    place_clip_preserving(s, track, clip, PRESERVE_OVERLAP_RECORD);
}

fn place_clip_preserving(s: &mut Session, track: TrackId, clip: Clip, preserve: &str) {
    preserve_fully_covered(s, track, clip.range(), preserve);
    clear_range(s, track, clip.range(), false);
    if let Some(pl) = s.track_mut(track).and_then(|t| t.playlist_mut()) {
        pl.clips.push(clip);
        pl.sort();
    }
}

/// Move every unlocked clip that lies completely inside `range` to a new alternate playlist, so an
/// edit that covers it can be undone back to the old material. Returns how many clips moved.
pub(crate) fn preserve_fully_covered(s: &mut Session, track: TrackId, range: Range, key: &str) -> usize {
    if range.is_empty() || !s.edit.flag(key) {
        return 0;
    }
    let Some(t) = s.track_mut(track) else { return 0 };
    let active = t.active_playlist;
    let Some(playlist) = t.playlists.get_mut(active) else { return 0 };
    let (covered, kept): (Vec<_>, Vec<_>) =
        std::mem::take(&mut playlist.clips).into_iter().partition(|c| !locked(c) && c.start >= range.start && c.end() <= range.end);
    if covered.is_empty() {
        playlist.clips = kept;
        return 0;
    }
    playlist.clips = kept;
    let name = format!("{}.{}", t.name, t.playlists.len() + 1);
    t.playlists.push(Playlist { name, clips: covered.clone() });
    covered.len()
}

/// Insert silence: shift material at/after `range.start` right by the range length (Insert Time;
/// Shuffle mode edits use [`make_room`]).
pub fn insert_silence(s: &mut Session, track: TrackId, range: Range) {
    if range.is_empty() {
        return;
    }
    separate_at(s, track, range.start);
    shift_from(s, track, range.start, range.len());
}

/// Move every clip that starts at or after `from` by `by`, locked or not.
pub fn shift_from(s: &mut Session, track: TrackId, from: Samples, by: Samples) {
    if let Some(pl) = s.track_mut(track).and_then(|t| t.playlist_mut()) {
        for c in pl.clips.iter_mut().filter(|c| c.start >= from) {
            c.start = c.start.saturating_add(by);
        }
    }
}

/// Time- or edit-locked: the clip doesn't move, and Shuffle stops at it.
pub fn locked(c: &Clip) -> bool {
    c.time_locked || c.edit_locked
}

/// A clip's place on its track, for working out Shuffle layouts without touching the clips.
#[derive(Clone, Copy)]
struct Span {
    id: ClipId,
    start: Samples,
    end: Samples,
    locked: bool,
}

fn spans(clips: &[Clip]) -> Vec<Span> {
    clips.iter().map(|c| Span { id: c.id, start: c.start, end: c.end(), locked: locked(c) }).collect()
}

/// Shuffle mode's ripple: the spans from `from` on move by `by`, up to the first locked one, which
/// stays put with everything after it. A move left stops at the session start, keeping their
/// spacing. Returns how far they moved and where the lock is (`Samples::MAX` when none).
fn ripple_spans(spans: &mut [Span], from: Samples, by: Samples) -> (Samples, Samples) {
    let lock = spans.iter().filter(|c| c.locked && c.start >= from).map(|c| c.start).min().unwrap_or(Samples::MAX);
    let moves = |c: &Span| c.start >= from && c.start < lock;
    let floor = spans.iter().filter(|c| moves(c)).map(|c| c.start).min().unwrap_or(0).max(0);
    let by = by.max(-floor);
    for c in spans.iter_mut().filter(|c| moves(c)) {
        c.start = c.start.saturating_add(by);
        c.end = c.end.saturating_add(by);
    }
    (by, lock)
}

/// [`ripple_spans`] on a track's clips.
fn ripple(s: &mut Session, track: TrackId, from: Samples, by: Samples) -> (Samples, Samples) {
    let Some(pl) = s.track_mut(track).and_then(|t| t.playlist_mut()) else { return (0, Samples::MAX) };
    let mut sp = spans(&pl.clips);
    let moved = ripple_spans(&mut sp, from, by);
    for (c, n) in pl.clips.iter_mut().zip(&sp) {
        c.start = n.start;
    }
    pl.sort();
    moved
}

/// Automation Follows Edit for a Shuffle ripple (`moved` from [`ripple`]): the points from `from`
/// up to the lock move with the clips, and when material closes up the points in the span that
/// goes away go too.
fn follow_automation(s: &mut Session, track: TrackId, from: Samples, (by, lock): (Samples, Samples)) {
    if !s.edit.automation_follows_edit || by == 0 {
        return;
    }
    let Some(t) = s.track_mut(track) else { return };
    for l in &mut t.automation {
        if by < 0 {
            l.clear_range(from.saturating_add(by), from);
        }
        for p in l.points.iter_mut().filter(|p| p.at >= from && p.at < lock) {
            p.at = p.at.saturating_add(by);
        }
        l.points.sort_by_key(|p| p.at);
        l.points.dedup_by_key(|p| p.at);
    }
}

/// With Automation Follows Edit, take the points in `[start, end)` off a track, timed from `origin`.
fn take_automation(s: &mut Session, track: TrackId, start: Samples, end: Samples, origin: Samples) -> Vec<(AutoParam, AutomationPoint)> {
    let mut out = Vec::new();
    if !s.edit.automation_follows_edit || end <= start {
        return out;
    }
    let Some(t) = s.track_mut(track) else { return out };
    for l in &mut t.automation {
        let taken = l.points.iter().filter(|p| p.at >= start && p.at < end);
        out.extend(taken.map(|p| (l.param.clone(), AutomationPoint { at: p.at.saturating_sub(origin), value: p.value })));
        l.clear_range(start, end);
    }
    out
}

fn put_automation(s: &mut Session, track: TrackId, origin: Samples, points: &[(AutoParam, AutomationPoint)]) {
    let Some(t) = s.track_mut(track) else { return };
    for (param, p) in points {
        t.lane_mut(param).set_point(origin.saturating_add(p.at), p.value);
    }
}

/// How far Shuffle mode can push the material from `at` on before it runs into a locked clip
/// (`Samples::MAX` when none follows).
pub fn shuffle_room(s: &Session, track: TrackId, at: Samples) -> Samples {
    let clips = s.track(track).map(|t| t.clips()).unwrap_or_default();
    let Some(lock) = clips.iter().filter(|c| locked(c) && c.end() > at).map(|c| c.start).min() else { return Samples::MAX };
    let end = clips.iter().filter(|c| c.end() > at && c.start < lock).map(Clip::end).fold(at, Samples::max);
    lock.saturating_sub(end)
}

/// Why Shuffle can't make room: a locked clip follows too closely.
pub const NO_ROOM: &str = "not enough room before a locked clip";
/// Why Shuffle can't make room: the point is inside a crossfade, which can't be pulled apart.
pub const IN_CROSSFADE: &str = "can't make room inside a crossfade";

/// Shuffle mode's room for `len` at `at`: later clips (and with Automation Follows Edit their
/// automation) move right. Refused, with nothing changed, when a locked clip is in the way or
/// `at` is inside a crossfade.
pub fn make_room(s: &mut Session, track: TrackId, at: Samples, len: Samples) -> Result<(), &'static str> {
    if len <= 0 {
        return Ok(());
    }
    let clips = s.track(track).map(|t| t.clips()).unwrap_or_default();
    if clips.iter().filter(|c| c.start <= at && at < c.end()).count() > 1 {
        return Err(IN_CROSSFADE);
    }
    if shuffle_room(s, track, at) < len {
        return Err(NO_ROOM);
    }
    separate_at(s, track, at);
    let moved = ripple(s, track, at, len);
    follow_automation(s, track, at, moved);
    Ok(())
}

/// Trim clips to keep only material inside `range`.
pub fn trim_to(s: &mut Session, track: TrackId, range: Range) -> usize {
    let tempo = s.tempo.clone();
    let tc = TimeCtx { tempo: &tempo, sr: s.sample_rate };
    let Some(pl) = s.track_mut(track).and_then(|t| t.playlist_mut()) else { return 0 };
    let mut n = 0;
    for c in &mut pl.clips {
        // Locked clips keep their extent, like they don't move for nudge.
        if locked(c) {
            continue;
        }
        if let Some(i) = c.range().intersect(&range)
            && i != c.range()
        {
            let old = c.start;
            c.trim_start_to(i.start);
            rebase_midi_start(c, old, tc);
            c.trim_end_to(i.end);
            n += 1;
        }
    }
    pl.sort();
    n
}

/// Trim the start of clips under `at` to `at` (Trim Start to Insertion).
pub fn trim_start_to(s: &mut Session, track: TrackId, at: Samples) -> usize {
    let tempo = s.tempo.clone();
    let tc = TimeCtx { tempo: &tempo, sr: s.sample_rate };
    let Some(pl) = s.track_mut(track).and_then(|t| t.playlist_mut()) else { return 0 };
    let mut n = 0;
    for c in &mut pl.clips {
        if locked(c) {
            continue;
        }
        if c.range().contains(at) && at > c.start {
            let old = c.start;
            c.trim_start_to(at);
            rebase_midi_start(c, old, tc);
            n += 1;
        }
    }
    n
}

/// Trim the end of clips after `at` to `at` (Trim End to Insertion).
pub fn trim_end_to(s: &mut Session, track: TrackId, at: Samples) -> usize {
    let Some(pl) = s.track_mut(track).and_then(|t| t.playlist_mut()) else { return 0 };
    let mut n = 0;
    for c in &mut pl.clips {
        if locked(c) {
            continue;
        }
        if at > c.start && at < c.end() {
            c.trim_end_to(at);
            n += 1;
        }
    }
    n
}

/// Source samples covered by `length` timeline samples of a clip with the given `stretch`.
fn source_len(length: Samples, stretch: f64) -> Samples {
    if stretch.is_finite() && stretch > 0.0 && (stretch - 1.0).abs() >= 1e-9 { (length as f64 / stretch).round() as Samples } else { length }
}

/// Heal separations inside `range`: merge neighbouring audio clips that continue the same file,
/// either touching (a split) or with an empty gap that matches the gap in the source (a cut).
pub fn heal(s: &mut Session, track: TrackId, range: Range) -> usize {
    let Some(pl) = s.track_mut(track).and_then(|t| t.playlist_mut()) else { return 0 };
    pl.sort();
    let mut out: Vec<Clip> = Vec::with_capacity(pl.clips.len());
    let mut healed = 0;
    for c in pl.clips.drain(..) {
        if let Some(prev) = out.last_mut() {
            let contiguous = c.start >= prev.end() && prev.end() >= range.start && c.start <= range.end;
            let gap = if contiguous { c.start.saturating_sub(prev.end()) } else { 0 };
            let same = match (&prev.content, &c.content) {
                (ClipContent::Audio { source: a, offset: oa }, ClipContent::Audio { source: b, offset: ob }) => {
                    a == b && oa.saturating_add(source_len(prev.length.saturating_add(gap), prev.stretch)) == *ob
                }
                _ => false,
            };
            let same_playback = prev.muted == c.muted && (prev.stretch - c.stretch).abs() < 1e-9 && (prev.gain_db - c.gain_db).abs() < 1e-6;
            if contiguous && same && same_playback {
                if !prev.gain_env.is_empty() || !c.gain_env.is_empty() {
                    join_gain_env(prev, &c);
                }
                prev.length = c.end().saturating_sub(prev.start);
                prev.fade_out = c.fade_out;
                healed += 1;
                continue;
            }
        }
        out.push(c);
    }
    pl.clips = out;
    healed
}

/// Give `l` the gain envelope of `l` followed by `r`, which starts at or after where `l` ends, so
/// every sample keeps its gain. Call it before `l.length` grows to cover `r`.
fn join_gain_env(l: &mut Clip, r: &Clip) {
    let cut = l.length;
    let seam = r.start.saturating_sub(l.start);
    let last = cut.saturating_sub(1);
    let (end_db, start_db) = (l.env_db_at(last), r.env_db_at(0));
    l.gain_env.retain(|&(at, _)| at < cut);
    l.gain_env.extend(r.gain_env.iter().filter(|&&(at, _)| at >= 0).map(|&(at, db)| (at.saturating_add(seam), db)));
    // Pin both sides of the seam where the joined points would interpolate across it.
    for (at, db) in [(seam, start_db), (last, end_db)] {
        if (l.env_db_at(at) - db).abs() > 1e-4 {
            let i = l.gain_env.partition_point(|&(t, _)| t < at);
            l.gain_env.insert(i, (at, db));
        }
    }
}

/// Move clips by `delta`, overwriting what they land on; `dest` sends whole tracks of them
/// elsewhere (see [`destinations`]). Same-track moves clamped to zero leave all material intact.
pub fn move_clips(s: &mut Session, ids: &[ClipId], delta: Samples, dest: &[(TrackId, TrackId)]) -> usize {
    move_clips_in_spans(s, ids, delta, dest, &[])
}

/// Move selected clips along with the silent portions of any range-based clip groups.
pub(crate) fn move_clips_in_spans(s: &mut Session, ids: &[ClipId], delta: Samples, dest: &[(TrackId, TrackId)], spans: &[(TrackId, Range)]) -> usize {
    let ids: HashSet<ClipId> = ids.iter().copied().collect();
    // Limit the shift before removing any clips, so a stationary edit cannot overwrite overlaps.
    let limit = s.tracks.iter().flat_map(|t| t.clips()).filter(|c| ids.contains(&c.id) && !locked(c)).map(|c| c.start.saturating_neg()).max();
    let delta = delta.max(limit.unwrap_or(0));
    if delta == 0 && dest.iter().all(|(from, to)| from == to) {
        return 0;
    }
    let mut moving: Vec<(TrackId, Clip)> = Vec::new();
    for t in &mut s.tracks {
        let tid = t.id;
        if let Some(pl) = t.playlist_mut() {
            pl.clips.retain(|c| {
                if ids.contains(&c.id) && !locked(c) {
                    moving.push((tid, c.clone()));
                    false
                } else {
                    true
                }
            });
        }
    }
    for &(track, r) in spans {
        clear_range(s, lands(dest, track), Range::new(r.start.saturating_add(delta), r.end.saturating_add(delta)), false);
    }
    let n = moving.len();
    let placed = moving.into_iter().map(|(tid, mut c)| {
        c.start = c.start.saturating_add(delta);
        (lands(dest, tid), c)
    });
    put_clips(s, placed.collect());
    n
}

/// Place moved clips, overwriting what they cover but not each other, so a crossfaded pair
/// moved together stays a crossfade.
pub(crate) fn put_clips(s: &mut Session, placed: Vec<(TrackId, Clip)>) {
    for (t, c) in &placed {
        clear_range(s, *t, c.range(), false);
    }
    for (t, c) in placed {
        if let Some(pl) = s.track_mut(t).and_then(|t| t.playlist_mut()) {
            pl.clips.push(c);
            pl.sort();
        }
    }
}

/// Whether the Edit window shows track `t`: not hidden, and not inside a closed folder at any level.
pub fn shown(s: &Session, t: &Track) -> bool {
    s.track_shown(t)
}

/// Where the tracks of clips `ids` go when track `from` goes to `to`: each keeps its distance
/// from it among the tracks the Edit window shows, or among all tracks when a hidden one is
/// involved. None when one would land past either end, or on a track that can't hold its clips.
pub fn destinations(s: &Session, ids: &[ClipId], from: TrackId, to: TrackId) -> Option<Vec<(TrackId, TrackId)>> {
    let ids: HashSet<ClipId> = ids.iter().copied().collect();
    let holds = |t: &Track| t.clips().iter().any(|c| ids.contains(&c.id));
    let visible = s.tracks.iter().filter(|t| t.id == from || t.id == to || holds(t)).all(|t| shown(s, t));
    let rows: Vec<&Track> = s.tracks.iter().filter(|t| !visible || shown(s, t)).collect();
    let row = |id: TrackId| rows.iter().position(|t| t.id == id).and_then(|i| isize::try_from(i).ok());
    let shift = row(to)? - row(from)?;
    s.tracks
        .iter()
        .filter(|t| holds(t))
        .map(|t| {
            let d = rows.get(usize::try_from(row(t.id)? + shift).ok()?)?;
            (d.kind.has_playlist() && (d.kind == t.kind || d.kind.is_midi() && t.kind.is_midi())).then_some((t.id, d.id))
        })
        .collect()
}

/// The track that clips on `t` land on under a [`destinations`] map.
pub fn lands(dest: &[(TrackId, TrackId)], t: TrackId) -> TrackId {
    dest.iter().find(|(from, _)| *from == t).map_or(t, |(_, d)| *d)
}

/// The earliest of clips `ids` that can move (neither time- nor edit-locked).
pub fn first_movable<'a>(s: &'a Session, ids: &[ClipId]) -> Option<&'a Clip> {
    ids.iter().filter_map(|id| s.find_clip(*id)).map(|(_, c)| c).filter(|c| !locked(c)).min_by_key(|c| c.start)
}

/// One Shuffle lift: where the hole the clip leaves starts and how long it is, how far the clips
/// after it actually close up (none past a lock, none before the session start) and where the
/// first locked clip after it is.
#[derive(Clone, Copy)]
struct Lift {
    id: ClipId,
    start: Samples,
    from: Samples,
    shift: Samples,
    by: Samples,
    lock: Samples,
}

/// Lifting the movable `moving` clips off a track's `spans` the Shuffle way, right to left, in
/// one pass: the lifts in that order, and the spans that stay at the starts they close up to.
/// A hole starts where the clips before it end (a crossfade partner keeps its material) and
/// closes up to the next clip, so silence after the lifted clip stays. Clips are ordered by
/// start, then id, so of two stacked clips the later one counts as after the other.
fn lift_plan(mut sp: Vec<Span>, moving: &HashSet<ClipId>) -> (Vec<Lift>, Vec<Span>) {
    sp.sort_by_key(|c| (c.start, c.id));
    let lifted = |c: &Span| !c.locked && moving.contains(&c.id);
    let reach: Vec<Samples> = std::iter::once(Samples::MIN)
        .chain(sp.iter().scan(Samples::MIN, |far, c| {
            *far = (*far).max(c.end);
            Some(*far)
        }))
        .collect();
    let mut lifts = Vec::new();
    let (mut next, mut next_moves, mut lock) = (None, false, Samples::MAX);
    for (i, c) in sp.iter().enumerate().rev() {
        if !lifted(c) {
            (next, next_moves) = (Some(c.start), !c.locked);
            if c.locked {
                lock = c.start;
            }
            continue;
        }
        let from = reach.get(i).map_or(c.start, |far| c.start.max(*far));
        let shift = next.unwrap_or(c.end).min(c.end).saturating_sub(from).max(0);
        let by = if next_moves { -shift.min(next.unwrap_or(0).max(0)) } else { 0 };
        next = next.map(|n| n.saturating_add(by));
        lifts.push(Lift { id: c.id, start: c.start, from, shift, by, lock });
    }
    let (mut by, mut pending) = (0, lifts.iter().rev());
    let mut staying = Vec::with_capacity(sp.len() - lifts.len());
    for c in sp {
        if lifted(&c) {
            by += pending.next().map_or(0, |l| l.by);
        } else if c.locked {
            by = 0;
            staying.push(c);
        } else {
            staying.push(Span { start: c.start.saturating_add(by), end: c.end.saturating_add(by), ..c });
        }
    }
    (lifts, staying)
}

/// Where Shuffle can land material on `track` once the movable `moving` clips have left it (later
/// clips close each gap): the clip boundaries, never inside a clip or a crossfade, sorted. Empty
/// for an empty track.
pub fn shuffle_slots(s: &Session, track: TrackId, moving: &[ClipId]) -> Vec<Samples> {
    let clips = s.track(track).map(|t| t.clips()).unwrap_or_default();
    let (_, mut sp) = lift_plan(spans(clips), &moving.iter().copied().collect());
    sp.sort_by_key(|c| c.start);
    let reach: Vec<Samples> = sp
        .iter()
        .scan(Samples::MIN, |far, c| {
            *far = (*far).max(c.end);
            Some(*far)
        })
        .collect();
    let inside = |b: Samples| reach.get(sp.partition_point(|c| c.start < b).wrapping_sub(1)).is_some_and(|far| *far > b);
    let mut slots: Vec<Samples> = sp.iter().flat_map(|c| [c.start, c.end]).filter(|b| !inside(*b)).collect();
    slots.sort_unstable();
    slots.dedup();
    slots
}

/// The slot nearest `at` (the earlier one on a tie), or the session start when there are none.
pub fn nearest_slot(slots: &[Samples], at: Samples) -> Samples {
    let i = slots.partition_point(|b| *b < at);
    [i.checked_sub(1), Some(i)].into_iter().flatten().filter_map(|i| slots.get(i)).copied().min_by_key(|b| b.abs_diff(at)).unwrap_or(0)
}

/// Where Shuffle mode lands material dropped at `at` on `track` (see [`shuffle_slots`]).
pub fn shuffle_slot(s: &Session, track: TrackId, at: Samples, moving: &[ClipId]) -> Samples {
    nearest_slot(&shuffle_slots(s, track, moving), at)
}

/// Lift the movable `moving` clips off a track the Shuffle way (see [`lift_plan`]); with
/// Automation Follows Edit their automation leaves with them. Returns the clips, each with that
/// automation timed from its start.
fn lift_all(s: &mut Session, track: TrackId, moving: &HashSet<ClipId>) -> Vec<(Clip, Vec<(AutoParam, AutomationPoint)>)> {
    let Some(clips) = s.track(track).map(|t| spans(t.clips())) else { return Vec::new() };
    let (lifts, staying) = lift_plan(clips, moving);
    let mut points: HashMap<ClipId, Vec<(AutoParam, AutomationPoint)>> = HashMap::new();
    for l in &lifts {
        points.insert(l.id, take_automation(s, track, l.from, l.from.saturating_add(l.shift), l.start));
        follow_automation(s, track, l.from.saturating_add(l.shift), (l.by, l.lock));
    }
    let Some(pl) = s.track_mut(track).and_then(|t| t.playlist_mut()) else { return Vec::new() };
    let starts: HashMap<ClipId, Samples> = staying.iter().map(|c| (c.id, c.start)).collect();
    let (out, kept): (Vec<Clip>, Vec<Clip>) = std::mem::take(&mut pl.clips).into_iter().partition(|c| points.contains_key(&c.id));
    pl.clips = kept;
    for c in &mut pl.clips {
        if let Some(start) = starts.get(&c.id) {
            c.start = *start;
        }
    }
    pl.sort();
    out.into_iter()
        .map(|c| {
            let p = points.remove(&c.id).unwrap_or_default();
            (c, p)
        })
        .collect()
}

/// The movable clips `ids` grouped by the track they land on (per `dest`): each destination and
/// the start of its earliest clip, which Shuffle lands on a slot; the others keep their distance.
pub fn shuffle_groups(s: &Session, ids: &[ClipId], dest: &[(TrackId, TrackId)]) -> Vec<(TrackId, Samples)> {
    let ids: HashSet<ClipId> = ids.iter().copied().collect();
    let mut groups: Vec<(TrackId, Samples)> = Vec::new();
    for t in &s.tracks {
        for c in t.clips().iter().filter(|c| ids.contains(&c.id) && !locked(c)) {
            let d = lands(dest, t.id);
            match groups.iter_mut().find(|g| g.0 == d) {
                Some(g) => g.1 = g.1.min(c.start),
                None => groups.push((d, c.start)),
            }
        }
    }
    groups
}

/// Move clips in Shuffle mode: each leaves its track (later clips close the gap, see
/// [`lift_plan`]), and the clips bound for each track land together, the earliest on the
/// [`shuffle_slot`] nearest `delta` away, pushing later clips right. With Automation Follows Edit
/// their automation travels with them. Refused, with the reason, when a locked clip or a
/// crossfade leaves no room.
pub fn shuffle_clips(s: &mut Session, ids: &[ClipId], delta: Samples, dest: &[(TrackId, TrackId)]) -> Result<usize, &'static str> {
    let groups: Vec<(TrackId, Samples, Samples)> =
        shuffle_groups(s, ids, dest).into_iter().map(|(d, first)| (d, first, shuffle_slot(s, d, first.saturating_add(delta), ids))).collect();
    let moving: HashSet<ClipId> = ids.iter().copied().collect();
    let sources: Vec<TrackId> = s.tracks.iter().filter(|t| t.clips().iter().any(|c| moving.contains(&c.id) && !locked(c))).map(|t| t.id).collect();
    let mut lifted = Vec::new();
    for t in sources {
        lifted.extend(lift_all(s, t, &moving).into_iter().map(|(c, points)| (lands(dest, t), c, points)));
    }
    for (d, first, at) in groups {
        let block: Vec<&(TrackId, Clip, Vec<(AutoParam, AutomationPoint)>)> = lifted.iter().filter(|l| l.0 == d).collect();
        let len = block.iter().map(|l| l.1.end()).max().unwrap_or(first).saturating_sub(first);
        make_room(s, d, at, len)?;
        let mut placed = Vec::new();
        for (_, c, points) in block {
            let mut c = c.clone();
            c.start = at.saturating_add(c.start.saturating_sub(first));
            put_automation(s, d, c.start, points);
            placed.push(c);
        }
        if let Some(pl) = s.track_mut(d).and_then(|t| t.playlist_mut()) {
            pl.clips.extend(placed);
            pl.sort();
        }
    }
    Ok(lifted.len())
}

/// How far a Grabber drag by `raw` moves `clip` in Grid mode: Absolute puts its sync point (its
/// start when it has none inside the clip) on the nearest grid line; Relative moves it by whole
/// grid steps, keeping its offset from the grid.
pub fn grid_delta(s: &Session, clip: &Clip, raw: Samples, relative: bool, moving: &[ClipId]) -> Samples {
    let sync = if (0..clip.length).contains(&clip.sync_point) { clip.sync_point } else { 0 };
    let anchor = clip.start.saturating_add(sync);
    let from = if relative { s.grid_line_at_or_before_excluding(anchor, moving) } else { anchor };
    s.snap_to_grid_excluding(from.saturating_add(raw), moving).saturating_sub(from)
}

/// Trim a clip's edges to `start` and/or `end` like the Trim tool, never past its file. In
/// Shuffle mode the start stays put (the material slides under it) and later clips follow the
/// change, up to a locked clip; otherwise a trim stops at the neighbouring clips.
pub fn trim_clip(s: &mut Session, id: ClipId, start: Option<Samples>, end: Option<Samples>, shuffle: bool) -> Option<Clip> {
    let (track, c, _) = proposed_trim(s, id, start, end, shuffle)?;
    let old = s.find_clip(id)?.1.range();
    let pl = s.track_mut(track).and_then(|t| t.playlist_mut())?;
    *pl.clip_mut(id)? = c.clone();
    pl.sort();
    if shuffle {
        let moved = ripple(s, track, old.start.saturating_add(1), c.end().saturating_sub(old.end));
        follow_automation(s, track, old.end, moved);
    }
    Some(c)
}

/// Bound the proposed edge without editing the session. A Shuffle start trim reports the source
/// boundary under the pointer, before shifting the material to its fixed timeline start.
pub fn preview_trim_edge(s: &Session, id: ClipId, to: Samples, start: bool, shuffle: bool) -> Option<Samples> {
    let (_, clip, start_at) = proposed_trim(s, id, start.then_some(to), (!start).then_some(to), shuffle)?;
    Some(if start { start_at } else { clip.end() })
}

fn proposed_trim(s: &Session, id: ClipId, start: Option<Samples>, end: Option<Samples>, shuffle: bool) -> Option<(TrackId, Clip, Samples)> {
    let (track, old) = s.find_clip(id).filter(|(_, c)| !c.edit_locked)?;
    let (mut lo, mut hi) = (Samples::MIN, Samples::MAX);
    if shuffle {
        let room = shuffle_room(s, track, old.end()).max(0);
        lo = old.start.saturating_sub(room);
        hi = old.end().saturating_add(room);
    } else {
        let others = s.track(track).map(|t| t.clips()).unwrap_or_default().iter().filter(|c| c.id != id);
        if let Some(prev) = others.clone().filter(|c| c.start < old.start).map(Clip::end).max() {
            lo = lo.max(prev.min(old.start));
        }
        if let Some(next) = others.filter(|c| c.start > old.start).map(|c| c.start).min() {
            hi = hi.min(next.max(old.end()));
        }
        lo = lo.max(0);
    }
    let file = |c: &Clip| {
        // The mixer plays from `offset + rel / stretch`, so file samples span `stretch` times as many timeline samples.
        let stretch = if c.stretch.is_finite() && c.stretch > 0.0 { c.stretch } else { 1.0 };
        let scale = |n: Samples| if (stretch - 1.0).abs() >= 1e-9 { (n as f64 * stretch).round() as Samples } else { n };
        let start = c.start.saturating_sub(scale(c.source_offset()));
        material_len(s, c).map(|n| (start.min(c.start), start.saturating_add(scale(n)).max(c.end())))
    };
    let t = TimeCtx::of(s);
    let mut c = old.clone();
    if let Some(at) = start {
        c.trim_start_to(at.max(file(&c).map_or(lo, |(f, _)| lo.max(f))));
        rebase_midi_start(&mut c, old.start, t);
    }
    let start_at = c.start;
    if shuffle {
        c.start = old.start;
    }
    if let Some(at) = end {
        c.trim_end_to(at.min(file(&c).map_or(hi, |(_, f)| hi.min(f))));
    }
    Some((track, c, start_at))
}

/// Length of the file or movie under a clip; None for MIDI, which has no end.
fn material_len(s: &Session, c: &Clip) -> Option<Samples> {
    match c.content {
        ClipContent::Audio { source, .. } => s.source(source).map(|src| i64::try_from(src.frames).unwrap_or(i64::MAX)),
        ClipContent::Video { source, .. } => s.video(source).map(|v| s.sample_rate.samples(v.duration.clamp(0.0, 1e7))),
        ClipContent::Midi { .. } => None,
    }
}

/// Translate the content while the clip's timeline interval stays fixed.
pub(crate) fn nudged_source_offset(s: &Session, c: &Clip, by: Samples) -> Option<Samples> {
    if !c.is_audio() || locked(c) || c.length <= 0 {
        return None;
    }
    let frames = material_len(s, c)?;
    let stretch = if c.stretch.is_finite() && c.stretch > 0.0 { c.stretch } else { 1.0 };
    let consumed = if (stretch - 1.0).abs() < 1e-9 { c.length } else { (c.length as f64 / stretch).ceil() as Samples };
    let last = frames.checked_sub(consumed).filter(|last| *last >= 0)?;
    // Selecting a later source window moves the audible material earlier on the timeline.
    let offset = c.source_offset();
    let source_step = source_len(by, stretch);
    if source_step == 0 {
        return None;
    }
    let next = offset.saturating_sub(source_step).clamp(0, last);
    (next != offset).then_some(next)
}

fn handle_on_timeline(samples: Samples, stretch: f64) -> Samples {
    let stretch = if stretch.is_finite() && stretch > 0.0 { stretch } else { 1.0 };
    (samples.max(0) as f64 * stretch).floor() as Samples
}

fn crossfade_tail_handle(s: &Session, c: &Clip) -> Samples {
    material_len(s, c).map_or(0, |n| handle_on_timeline(n.saturating_sub(c.source_offset()), c.stretch).saturating_sub(c.length))
}

/// The first proposed audio crossfade on the selected track. The returned temporary clips use
/// the same source handles and fade boundaries as Create Fades.
pub fn preview_crossfade(s: &Session, track: TrackId, range: Range, shape: FadeShape) -> Option<(Clip, Clip)> {
    if range.is_empty() {
        return None;
    }
    let mut clips: Vec<_> = s.track(track)?.clips().iter().filter(|c| c.start <= range.end && c.end() >= range.start).collect();
    clips.sort_by_key(|c| (c.start, c.id.0));
    clips.windows(2).find_map(|pair| {
        let [a, b] = pair else { return None };
        if a.is_audio() && b.is_audio() { proposed_crossfade(a, b, range, crossfade_tail_handle(s, a), shape) } else { None }
    })
}

fn proposed_crossfade(a: &Clip, b: &Clip, range: Range, a_handle: Samples, shape: FadeShape) -> Option<(Clip, Clip)> {
    let boundary = a.end();
    if b.start != boundary || range.start > boundary || range.end < boundary {
        return None;
    }
    let before = boundary - range.start.max(a.start);
    let after = range.end.min(b.end()) - boundary;
    let mut ext_a = after.min(a_handle).max(0);
    let mut ext_b = before.min(handle_on_timeline(b.source_offset(), b.stretch));
    let one_sided = before == 0 || after == 0;
    if one_sided {
        if !a.is_audio() || !b.is_audio() || locked(a) || locked(b) {
            return None;
        }
        // If a range abuts more than one splice, leave room for an existing opposite fade.
        ext_a = ext_a.min(b.length.saturating_sub(b.fade_out.len));
        ext_b = ext_b.min(a.length.saturating_sub(a.fade_in.len));
        if ext_a == 0 && ext_b == 0 {
            return None;
        }
    }

    let (mut a, mut b) = (a.clone(), b.clone());
    a.length += ext_a;
    b.trim_start_to(b.start - ext_b);
    // On one side, both curves occupy the same interval, bounded by the available handle.
    let (out_len, in_len) = if one_sided { (ext_a + ext_b, ext_a + ext_b) } else { (ext_a + before, ext_b + after) };
    a.fade_out = Fade { len: out_len.min(a.length), shape, curvature: 0.0 };
    b.fade_in = Fade { len: in_len.min(b.length), shape, curvature: 0.0 };
    Some((a, b))
}

pub(crate) fn crossfade_overlap(outgoing: &Clip, incoming: &Clip) -> Option<Range> {
    soundcraft_model::fade_link::overlap(outgoing, incoming)
}

/// Move one contributing clip without overwriting the sources of its adjacent crossfades.
pub(crate) fn nudge_crossfaded_clip(s: &mut Session, id: ClipId, requested: Samples) -> Result<Option<Samples>, &'static str> {
    let Some((track, moving)) = s.find_clip(id) else { return Ok(None) };
    let Some(clips) = s.track(track).map(Track::clips) else { return Ok(None) };
    let Some(index) = clips.iter().position(|clip| clip.id == id) else { return Ok(None) };
    let previous = index.checked_sub(1).and_then(|i| clips.get(i)).filter(|clip| crossfade_overlap(clip, moving).is_some());
    let next = clips.get(index + 1).filter(|clip| crossfade_overlap(moving, clip).is_some());
    if previous.is_none() && next.is_none() {
        return Ok(None);
    }
    if locked(moving) || previous.is_some_and(locked) || next.is_some_and(locked) {
        return Err("unlock both clips before moving a crossfade contribution");
    }

    let min = previous.map_or(0, |clip| maximum_refit_overlap(clip, moving).saturating_neg().saturating_add(clip.end()));
    let max = next.map_or(soundcraft_time::MAX_POSITION, |clip| clip.start.saturating_add(maximum_refit_overlap(moving, clip)));
    let earliest = min.max(0).saturating_sub(moving.start).min(0);
    let latest = max.min(soundcraft_time::MAX_POSITION).saturating_sub(moving.end()).max(0);
    let by = requested.clamp(earliest, latest);
    if by == 0 {
        return Ok(Some(0));
    }

    let mut moving = moving.clone();
    moving.start += by;
    let mut updated = Vec::with_capacity(3);
    if let Some(mut clip) = previous.cloned() {
        refit_pair(&mut clip, &mut moving);
        updated.push(clip);
    }
    if let Some(mut clip) = next.cloned() {
        refit_pair(&mut moving, &mut clip);
        updated.push(clip);
    }
    let landing = moving.range();
    updated.push(moving);
    let playlist = s.track_mut(track).and_then(Track::playlist_mut).ok_or("the crossfade playlist is unavailable")?;
    playlist.clips.retain(|clip| !updated.iter().any(|kept| kept.id == clip.id));
    clear_range(s, track, landing, false);
    let playlist = s.track_mut(track).and_then(Track::playlist_mut).ok_or("the crossfade playlist is unavailable")?;
    playlist.clips.extend(updated);
    playlist.sort();
    Ok(Some(by))
}

fn maximum_refit_overlap(outgoing: &Clip, incoming: &Clip) -> Samples {
    // Leave both other edges alone, including any fades already present there.
    let room = outgoing.length.saturating_sub(outgoing.fade_in.len).min(incoming.length.saturating_sub(incoming.fade_out.len));
    room.max(outgoing.end().saturating_sub(incoming.start))
}

fn refit_pair(outgoing: &mut Clip, incoming: &mut Clip) {
    let overlap = outgoing.end().saturating_sub(incoming.start);
    if overlap > 0 {
        outgoing.fade_out.len = overlap;
        incoming.fade_in.len = overlap;
    } else {
        outgoing.fade_out = Fade::default();
        incoming.fade_in = Fade::default();
    }
}

fn selected_crossfade(a: &Clip, b: &Clip, range: Range) -> bool {
    !locked(a) && !locked(b) && crossfade_overlap(a, b).is_some_and(|overlap| range.start <= overlap.start && range.end >= overlap.end)
}

/// Shift an exactly selected crossfade while keeping the original source alignment on each side.
pub(crate) fn shifted_crossfade(s: &Session, track: TrackId, range: Range, requested: Samples) -> Option<(Clip, Clip, Samples)> {
    let clips = s.track(track)?.clips();
    let index = clips.windows(2).position(|pair| crossfade_overlap(&pair[0], &pair[1]) == Some(range))?;
    let (mut a, mut b) = (clips[index].clone(), clips[index + 1].clone());
    if locked(&a) || locked(&b) {
        return Some((a, b, 0));
    }

    // Leave both opposite-edge fades in place and avoid crossing any neighboring clip.
    let first = a.start.saturating_add(a.fade_in.len.max(a.fade_out.len.saturating_sub(range.len())));
    let last = b.end().saturating_sub(b.fade_out.len.max(b.fade_in.len.saturating_sub(range.len())));
    let before = clips[..index].iter().map(Clip::end).max().unwrap_or(0);
    let after = clips.get(index + 2).map_or(soundcraft_time::MAX_POSITION, |clip| clip.start);
    let head = handle_on_timeline(b.source_offset(), b.stretch);
    let tail = crossfade_tail_handle(s, &a);
    let earliest = first.max(before).max(0).saturating_sub(range.start).max(-head).min(0);
    let latest = last.min(after).saturating_sub(range.end).min(tail).max(0);
    let by = requested.clamp(earliest, latest);
    if by != 0 {
        a.trim_end_to(a.end().saturating_add(by));
        b.trim_start_to(b.start.saturating_add(by));
    }
    Some((a, b, by))
}

/// Propose a shape change on the first existing crossfade entirely inside the edit range.
pub fn preview_reshaped_crossfade(s: &Session, track: TrackId, range: Range, shape: FadeShape) -> Option<(Clip, Clip)> {
    let (a, b) = s.track(track)?.clips().windows(2).find_map(|pair| {
        let [a, b] = pair else { return None };
        selected_crossfade(a, b, range).then_some((a, b))
    })?;
    let (mut a, mut b) = (a.clone(), b.clone());
    a.fade_out.shape = shape;
    b.fade_in.shape = shape;
    Some((a, b))
}

/// Change the shape of each selected crossfade in place, keeping its clip and curve boundaries.
pub fn reshape_crossfades(s: &mut Session, track: TrackId, range: Range, shape: FadeShape) -> usize {
    if let Some(count) = group_fade::reshape(s, track, range, shape) {
        return count;
    }
    let Some(playlist) = s.track_mut(track).and_then(|track| track.playlist_mut()) else { return 0 };
    let mut found = 0;
    for i in 1..playlist.clips.len() {
        let (earlier, later) = playlist.clips.split_at_mut(i);
        let (a, b) = (&mut earlier[i - 1], &mut later[0]);
        if selected_crossfade(a, b, range) {
            a.fade_out.shape = shape;
            b.fade_in.shape = shape;
            found += 1;
        }
    }
    found
}

/// Create fades from a selection: a range touching a splice can crossfade adjacent clips.
/// An isolated start or end receives its own edge fade.
pub fn create_fades(s: &mut Session, track: TrackId, range: Range, shape: FadeShape) -> usize {
    if range.is_empty() {
        return 0;
    }
    match group_fade::plan(s, track, range, shape) {
        group_fade::Match::Ordinary => {}
        group_fade::Match::Blocked => return 0,
        group_fade::Match::External(plan) => return plan.apply(s),
    }
    let handles: HashMap<ClipId, Samples> = {
        let Some(tr) = s.track(track) else { return 0 };
        tr.clips().iter().map(|c| (c.id, crossfade_tail_handle(s, c))).collect()
    };
    let Some(pl) = s.track_mut(track).and_then(|t| t.playlist_mut()) else { return 0 };
    pl.sort();
    let mut made = 0;
    let mut xfaded: Vec<ClipId> = Vec::new();
    let n = pl.clips.len();
    // Crossfades between adjacent clips whose boundary is inside or abuts the range.
    for i in 0..n.saturating_sub(1) {
        let (earlier, later) = pl.clips.split_at_mut(i + 1);
        let (Some(a), Some(b)) = (earlier.last_mut(), later.first_mut()) else { continue };
        let a_handle = handles.get(&a.id).copied().unwrap_or(0);
        if let Some((outgoing, incoming)) = proposed_crossfade(a, b, range, a_handle, shape) {
            *a = outgoing;
            *b = incoming;
            made += 1;
            xfaded.push(a.id);
            xfaded.push(b.id);
        }
    }
    for c in pl.clips.iter_mut().filter(|c| !xfaded.contains(&c.id)) {
        if range.start <= c.start && range.end > c.start && range.end < c.end() {
            c.fade_in = Fade { len: range.end - c.start, shape, curvature: 0.0 };
            made += 1;
        } else if range.end >= c.end() && range.start > c.start && range.start < c.end() {
            c.fade_out = Fade { len: c.end() - range.start, shape, curvature: 0.0 };
            made += 1;
        }
    }
    made
}

/// Remove fades on clips touching `range`.
pub fn delete_fades(s: &mut Session, track: TrackId, range: Range) -> usize {
    if let Some(count) = group_fade::delete(s, track, range) {
        return count;
    }
    let Some(pl) = s.track_mut(track).and_then(|t| t.playlist_mut()) else { return 0 };
    let mut n = 0;
    let mut touched: HashSet<ClipId> = HashSet::new();
    for c in &mut pl.clips {
        if c.range().overlaps(&range) || (range.is_empty() && c.range().contains(range.start)) {
            touched.insert(c.id);
            if c.fade_in.len > 0 || c.fade_out.len > 0 {
                n += 1;
            }
            c.fade_in = Fade::default();
            c.fade_out = Fade::default();
        }
    }
    // Overlapping (crossfaded) neighbours in the range are trimmed back to the midpoint; other overlaps stay as they are.
    pl.sort();
    for i in 0..pl.clips.len().saturating_sub(1) {
        let (Some(a_end), Some(b_start)) = (pl.clips.get(i).map(Clip::end), pl.clips.get(i + 1).map(|c| c.start)) else { continue };
        let in_range = pl.clips.get(i).is_some_and(|a| touched.contains(&a.id)) || pl.clips.get(i + 1).is_some_and(|b| touched.contains(&b.id));
        if in_range && a_end > b_start {
            let mid = b_start + (a_end - b_start) / 2;
            if let Some(a) = pl.clips.get_mut(i) {
                a.trim_end_to(mid);
            }
            if let Some(b) = pl.clips.get_mut(i + 1) {
                b.trim_start_to(mid);
            }
        }
    }
    // Trimming can move a start past a later clip's start when one clip overlapped several.
    pl.sort();
    for id in touched {
        soundcraft_model::fade_link::unlink(&mut s.edit, id, true);
        soundcraft_model::fade_link::unlink(&mut s.edit, id, false);
        clip_gain::set_fade_offset(&mut s.edit, id, true, 0);
        clip_gain::set_fade_offset(&mut s.edit, id, false, 0);
    }
    n
}

#[cfg(test)]
mod tests;
