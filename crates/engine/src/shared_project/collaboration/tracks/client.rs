use super::{Action, BLOCK_FRAMES, MAX_BYTES, MAX_CHANNELS, MAX_CLIPS, SharedClip, Snapshot, digest, valid_digest};
use crate::cmd::{CommandSpec, always, bad, track_param};
use crate::{Engine, EngineError, Result, cmd, io};
use serde_json::{Value, json};
use soundcraft_model::{ClipContent, ClipId, FileFormat, Session, SourceId, TrackId, TrackKind};
use soundcraft_time::Samples;
use std::collections::{BTreeMap, HashSet};

const PREFIX: &str = "collab.track_binding.";

pub(in crate::shared_project::collaboration) fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(query "collab.tracks", "Shared Audio Tracks", [], None, "{project}", always, list),
        cmd!(query "collab.track_share", "Share Audio Track", [], None, "{project, track} shares only the active audio playlist", always, share),
        cmd!(query "collab.track_publish", "Publish Shared Track Revision", [], None, "{project, key} publishes edits on the bound track", always, publish),
        cmd!(query "collab.track_review", "Review Shared Track Revision", [], None, "{project, key, revision}", always, review),
        cmd!(
            "collab.track_apply",
            "Apply Shared Track Revision",
            [],
            None,
            "{project, key, revision, resolution?: keep_local|use_incoming} applies just this reviewed track",
            always,
            apply
        ),
        cmd!(query "collab.track_request_ownership", "Request Shared Track Ownership", [], None, "{project, key}", always, request_ownership),
        cmd!(query "collab.track_transfer_ownership", "Transfer Shared Track Ownership", [], None, "{project, key, member}", always, transfer_ownership),
    ]
}

fn call(e: &Engine, project: u64, action: Action) -> Result<Value> {
    super::super::request(e, super::super::Command::Track { project, change: action })
}

fn project(id: &str, p: &Value) -> Result<u64> {
    super::super::number(id, p, "project")
}

fn key<'a>(id: &str, p: &'a Value) -> Result<&'a str> {
    let key = super::super::string(id, p, "key")?;
    if !valid_digest(key) {
        return Err(bad(id, "choose a valid shared track key"));
    }
    Ok(key)
}

#[derive(Clone, Copy)]
struct Binding<'a> {
    key: &'a str,
    track: TrackId,
    revision: u64,
    baseline: &'a str,
}

fn bindings(s: &Session) -> impl Iterator<Item = Binding<'_>> {
    s.edit.flags.range(PREFIX.to_owned()..).take_while(|flag| flag.starts_with(PREFIX)).filter_map(|flag| {
        let mut fields = flag.strip_prefix(PREFIX)?.split('.');
        let key = fields.next().filter(|key| valid_digest(key))?;
        let track = TrackId(fields.next()?.parse().ok()?);
        let revision = fields.next()?.parse().ok()?;
        let baseline = fields.next().filter(|key| valid_digest(key))?;
        (fields.next().is_none() && s.track(track).is_some()).then_some(Binding { key, track, revision, baseline })
    })
}

fn bind(s: &mut Session, key: &str, track: TrackId, revision: u64, baseline: &str) {
    let prefix = format!("{PREFIX}{key}.");
    s.edit.flags.retain(|flag| !flag.starts_with(&prefix));
    s.edit.set_flag(&format!("{prefix}{}.{revision}.{baseline}", track.0), true);
}

struct Capture {
    snapshot: Snapshot,
    blobs: BTreeMap<String, Vec<u8>>,
    locators: Vec<(SourceId, Samples)>,
}

fn fingerprint(snapshot: &Snapshot) -> Result<String> {
    serde_json::to_vec(snapshot).map(|data| digest(&data)).map_err(|_| EngineError::Io("Could not encode the shared track edit".into()))
}

fn unsupported(id: &str) -> EngineError {
    bad(id, "share an unfrozen sample-based audio track with available audio and no stretched clips")
}

fn capture(s: &Session, track: TrackId, id: &str) -> Result<Capture> {
    let t = s.track(track).ok_or_else(|| bad(id, "the local track is missing"))?;
    if t.kind != TrackKind::Audio || t.frozen || t.ticks_timebase || t.elastic.is_some() || t.clips().len() > MAX_CLIPS {
        return Err(unsupported(id));
    }
    let mut snapshot = Snapshot { name: t.name.clone(), format: t.format, color: t.color, hz: s.sample_rate.hz(), clips: Vec::new() };
    let mut locators = Vec::new();
    let mut blobs = BTreeMap::new();
    let mut total = 0usize;
    for clip in t.clips() {
        let ClipContent::Audio { source, offset } = clip.content else { return Err(unsupported(id)) };
        let audio = s.pool.get(source).ok_or_else(|| unsupported(id))?;
        let channels = audio.buffer.channels.len();
        let start = usize::try_from(offset).map_err(|_| unsupported(id))?;
        let frames = usize::try_from(clip.length).map_err(|_| unsupported(id))?;
        let end = start.checked_add(frames).ok_or_else(|| unsupported(id))?;
        if !(1..=MAX_CHANNELS).contains(&channels)
            || clip.stretch != 1.0
            || frames == 0
            || audio.buffer.sample_rate != snapshot.hz
            || audio.buffer.channels.iter().any(|c| end > c.len())
        {
            return Err(unsupported(id));
        }
        total = total.saturating_add(frames.saturating_mul(channels * size_of::<f32>()));
        if total > MAX_BYTES {
            return Err(EngineError::Io(super::super::Error::Limit.label().into()));
        }
        let mut indices = Vec::new();
        for block in (start..end).step_by(BLOCK_FRAMES) {
            let end = end.min(block + BLOCK_FRAMES);
            let mut bytes = Vec::with_capacity((end - block) * channels * size_of::<f32>());
            for frame in block..end {
                for channel in &audio.buffer.channels {
                    let sample = channel[frame];
                    if !sample.is_finite() {
                        return Err(unsupported(id));
                    }
                    bytes.extend_from_slice(&sample.to_le_bytes());
                }
            }
            let hash = digest(&bytes);
            indices.push(hash.clone());
            blobs.entry(hash).or_insert(bytes);
        }
        locators.push((source, offset));
        let mut clip = clip.clone();
        clip.id = ClipId(0);
        clip.content = ClipContent::Audio { source: SourceId(0), offset: 0 };
        clip.group = None;
        clip.loop_id = None;
        clip.auto_name = None;
        snapshot.clips.push(SharedClip { clip, channels: channels as u8, blocks: indices });
    }
    snapshot.manifest().map_err(|e| EngineError::Io(e.label().into()))?;
    Ok(Capture { snapshot, blobs, locators })
}

fn upload(e: &Engine, id: u64, blobs: BTreeMap<String, Vec<u8>>) -> Result<usize> {
    let names: Vec<_> = blobs.keys().cloned().collect();
    let mut missing = HashSet::new();
    for hashes in names.chunks(1024) {
        let report = call(e, id, Action::Probe { hashes: hashes.to_vec() })?;
        missing.extend(strings(&report["missing"]).map(str::to_owned));
    }
    let mut uploaded = 0;
    for (hash, bytes) in blobs {
        if missing.contains(&hash) {
            let report = call(e, id, Action::Put { hash, bytes })?;
            uploaded += usize::from(report["stored"].as_bool().unwrap_or_default());
        }
    }
    Ok(uploaded)
}

fn strings(value: &Value) -> impl Iterator<Item = &str> {
    value.as_array().into_iter().flatten().filter_map(Value::as_str)
}

fn list(e: &mut Engine, p: &Value) -> Result<Value> {
    let mut data = call(e, project("collab.tracks", p)?, Action::List)?;
    if let Some(rows) = data["tracks"].as_array_mut() {
        for row in rows {
            if let Some(b) = bindings(e.session()).find(|b| Some(b.key) == row["key"].as_str()) {
                row["local_track"] = json!(b.track.0);
                row["local_revision"] = json!(b.revision);
            }
        }
    }
    Ok(data)
}

fn share(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "collab.track_share";
    let id = project(ID, p)?;
    let track = track_param(e, ID, p, "track")?
        .or_else(|| {
            let selected = &e.session().edit.selected_tracks;
            (selected.len() == 1).then(|| selected.first().copied()).flatten()
        })
        .ok_or_else(|| bad(ID, "select a single audio track to share"))?;
    if bindings(e.session()).any(|b| b.track == track) {
        return Err(bad(ID, "this local track already has a collaboration binding"));
    }
    let Capture { snapshot, blobs, .. } = capture(e.session(), track, ID)?;
    let baseline = fingerprint(&snapshot)?;
    let uploaded = upload(e, id, blobs)?;
    let mut result = call(e, id, Action::Share { snapshot })?;
    let (key, revision) = reference_fields(ID, &result)?;
    bind(e.session_mut(), key, track, revision, &baseline);
    result["uploaded_chunks"] = json!(uploaded);
    Ok(result)
}

fn reference_fields<'a>(id: &str, data: &'a Value) -> Result<(&'a str, u64)> {
    let key = key(id, data)?;
    let revision = super::super::number(id, data, "revision")?;
    Ok((key, revision))
}

fn publish(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "collab.track_publish";
    let id = project(ID, p)?;
    let key = key(ID, p)?;
    let b = bindings(e.session()).find(|b| b.key == key).ok_or_else(|| bad(ID, "apply the shared track to this session first"))?;
    call(e, id, Action::CheckPublish { key: key.into(), base: b.revision })?;
    let Capture { snapshot, blobs, .. } = capture(e.session(), b.track, ID)?;
    let baseline = fingerprint(&snapshot)?;
    let uploaded = upload(e, id, blobs)?;
    let mut result = call(e, id, Action::Publish { key: key.into(), base: b.revision, snapshot })?;
    let revision = super::super::number(ID, &result, "revision")?;
    let track = b.track;
    bind(e.session_mut(), key, track, revision, &baseline);
    result["uploaded_chunks"] = json!(uploaded);
    Ok(result)
}

fn download(e: &Engine, project: u64, snapshot: &Snapshot, blobs: &mut BTreeMap<String, Vec<u8>>) -> Result<usize> {
    let mut downloaded = 0;
    for (hash, size) in snapshot.manifest().map_err(|e| EngineError::Io(e.label().into()))? {
        if blobs.get(hash).is_some_and(|bytes| bytes.len() == size) {
            continue;
        }
        let mut result = call(e, project, Action::Get { hash: hash.into() })?;
        let bytes: Vec<u8> = serde_json::from_value(result["bytes"].take()).map_err(|_| EngineError::Io("Invalid shared audio block".into()))?;
        if bytes.len() != size || digest(&bytes) != hash {
            return Err(EngineError::Io("Shared audio block failed verification".into()));
        }
        blobs.insert(hash.to_owned(), bytes);
        downloaded += 1;
    }
    Ok(downloaded)
}

fn fetch(e: &Engine, id: u64, key: &str, revision: u64) -> Result<(Snapshot, Value)> {
    let mut report = call(e, id, Action::Review { key: key.into(), revision })?;
    let from = report["author"].take();
    let snapshot = serde_json::from_value(report["snapshot"].take()).map_err(|_| EngineError::Io("Invalid shared track snapshot".into()))?;
    Ok((snapshot, from))
}

fn clip_summary(snapshot: &Snapshot) -> Value {
    json!({"name":snapshot.name,"clips":snapshot.clips.iter().map(|item|
        json!({"name":item.clip.name,"at":item.clip.start,"length":item.clip.length})
    ).collect::<Vec<_>>()})
}

fn review(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "collab.track_review";
    let key = key(ID, p)?;
    let revision = super::super::number(ID, p, "revision")?;
    let (snapshot, author) = fetch(e, project(ID, p)?, key, revision)?;
    let mut local = Value::Null;
    let mut conflict = false;
    if let Some(binding) = bindings(e.session()).find(|b| b.key == key) {
        let capture = capture(e.session(), binding.track, ID)?;
        conflict = fingerprint(&capture.snapshot)? != binding.baseline;
        local = clip_summary(&capture.snapshot);
        local["revision"] = json!(binding.revision);
    }
    Ok(json!({"revision":revision,"author":author,"incoming":clip_summary(&snapshot),"local":local,"conflict":conflict}))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Resolution {
    KeepLocal,
    UseIncoming,
}

fn apply(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "collab.track_apply";
    let project = project(ID, p)?;
    let key = key(ID, p)?;
    let revision = super::super::number(ID, p, "revision")?;
    let resolution = match p.get("resolution").and_then(Value::as_str) {
        Some("keep_local") => Some(Resolution::KeepLocal),
        Some("use_incoming") => Some(Resolution::UseIncoming),
        None => None,
        _ => return Err(bad(ID, "choose keep_local or use_incoming")),
    };
    let (snapshot, _) = fetch(e, project, key, revision)?;
    if snapshot.hz != e.session().sample_rate.hz() {
        return Err(bad(ID, "the shared track needs the same session sample rate"));
    }
    let binding = bindings(e.session()).find(|b| b.key == key);
    let track = binding.map(|b| b.track);
    let baseline_before = binding.map(|b| b.baseline.to_owned());
    let mut conflict = false;
    let mut prior = match binding {
        Some(b) => {
            let capture = capture(e.session(), b.track, ID)?;
            if capture.snapshot.format != snapshot.format {
                return Err(bad(ID, "the bound track channel format has changed"));
            }
            conflict = fingerprint(&capture.snapshot)? != b.baseline;
            if conflict && resolution.is_none() {
                return Err(bad(ID, "the bound track has unpublished local edits"));
            }
            if !conflict && b.revision == revision {
                return Ok(json!({"track":b.track,"revision":revision,"downloaded_chunks":0}));
            }
            Some(capture)
        }
        None => None,
    };
    let mut blobs = prior.as_mut().map_or_else(BTreeMap::new, |capture| std::mem::take(&mut capture.blobs));
    let downloaded = download(e, project, &snapshot, &mut blobs)?;
    let s = e.session_mut();
    if conflict && resolution == Some(Resolution::KeepLocal) {
        let name = format!("{} (Incoming comparison)", snapshot.name);
        let comparison = s.add_track(TrackKind::Audio, snapshot.format, Some(&name));
        install(s, comparison, snapshot, prior.as_ref(), &blobs, ID)?;
        mute_comparison(s, comparison, &name, ID)?;
        let track = track.ok_or_else(|| bad(ID, "bound track not found"))?;
        let baseline = baseline_before.ok_or_else(|| bad(ID, "bound track has no baseline"))?;
        bind(s, key, track, revision, &baseline);
        return Ok(json!({"track":track,"comparison":comparison,"revision":revision,"downloaded_chunks":downloaded}));
    }
    let replacement = if conflict { Some(archive_local(s, track.ok_or_else(|| bad(ID, "bound track not found"))?, ID)?) } else { None };
    let track = track.unwrap_or_else(|| s.add_track(TrackKind::Audio, snapshot.format, Some(&snapshot.name)));
    install(s, track, snapshot, prior.as_ref(), &blobs, ID)?;
    let baseline = fingerprint(&capture(s, track, ID)?.snapshot)?;
    bind(s, key, track, revision, &baseline);
    Ok(json!({"track":track,"comparison":replacement,"revision":revision,"downloaded_chunks":downloaded}))
}

fn mute_comparison(s: &mut Session, id: TrackId, name: &str, command: &str) -> Result<()> {
    let label = s.unique_track_name(name);
    let track = s.track_mut(id).ok_or_else(|| bad(command, "comparison track not found"))?;
    if track.name != name {
        track.name = label;
    }
    track.mixer.mute = true;
    track.inactive = true;
    Ok(())
}

fn archive_local(s: &mut Session, local: TrackId, command: &str) -> Result<TrackId> {
    let track = s.track(local).ok_or_else(|| bad(command, "bound track not found"))?;
    let name = format!("{} (Local comparison)", track.name);
    let (format, color, mut clips) = (track.format, track.color, track.clips().to_vec());
    let comparison = s.add_track(TrackKind::Audio, format, Some(&name));
    for clip in &mut clips {
        clip.id = s.new_clip_id();
        clip.group = None;
        clip.loop_id = None;
    }
    let archive = s.track_mut(comparison).ok_or_else(|| bad(command, "comparison track not found"))?;
    archive.color = color;
    archive.playlist_mut().ok_or_else(|| bad(command, "comparison track has no playlist"))?.clips = clips;
    mute_comparison(s, comparison, &name, command)?;
    Ok(comparison)
}

fn install(s: &mut Session, track: TrackId, snapshot: Snapshot, prior: Option<&Capture>, blobs: &BTreeMap<String, Vec<u8>>, id: &str) -> Result<()> {
    let mut clips = Vec::with_capacity(snapshot.clips.len());
    for item in snapshot.clips {
        let same = prior.and_then(|prev| {
            prev.snapshot
                .clips
                .iter()
                .position(|old| old.channels == item.channels && old.blocks == item.blocks && old.clip.length == item.clip.length)
                .and_then(|index| prev.locators.get(index))
                .copied()
        });
        let (source, offset) = match same {
            Some(locator) => locator,
            None => (io::add_source(s, &item.clip.name, decode(&item, snapshot.hz, blobs, id)?, None, FileFormat::Wav), 0),
        };
        let mut clip = item.clip;
        clip.id = s.new_clip_id();
        clip.content = ClipContent::Audio { source, offset };
        clips.push(clip);
    }
    let name = s.track(track).filter(|old| old.name == snapshot.name).map_or_else(|| s.unique_track_name(&snapshot.name), |t| t.name.clone());
    let replaced: HashSet<_> = s.track(track).into_iter().flat_map(|track| track.clips()).map(|clip| clip.id).collect();
    s.edit.selected_clips.retain(|id| !replaced.contains(id));
    let target = s.track_mut(track).ok_or_else(|| bad(id, "bound track not found"))?;
    target.name = name;
    target.color = snapshot.color;
    target.playlist_mut().ok_or_else(|| bad(id, "bound track has no active playlist"))?.clips = clips;
    Ok(())
}

fn decode(item: &SharedClip, hz: u32, blobs: &BTreeMap<String, Vec<u8>>, id: &str) -> Result<craft_audio::AudioBuffer> {
    let mut channels = vec![Vec::new(); usize::from(item.channels)];
    for block in &item.blocks {
        let bytes = blobs.get(block).ok_or_else(|| bad(id, "shared audio is incomplete"))?;
        for (i, bytes) in bytes.chunks_exact(size_of::<f32>()).enumerate() {
            let sample = f32::from_le_bytes(bytes.try_into().map_err(|_| bad(id, "invalid shared PCM"))?);
            if !sample.is_finite() {
                return Err(bad(id, "invalid shared PCM"));
            }
            let ch = i % channels.len();
            channels[ch].push(sample);
        }
    }
    Ok(craft_audio::AudioBuffer { sample_rate: hz, channels })
}

fn request_ownership(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "collab.track_request_ownership";
    call(e, project(ID, p)?, Action::RequestOwnership { key: key(ID, p)?.into() })
}

fn transfer_ownership(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "collab.track_transfer_ownership";
    let member = super::super::string(ID, p, "member")?;
    call(e, project(ID, p)?, Action::TransferOwnership { key: key(ID, p)?.into(), member: member.into() })
}
