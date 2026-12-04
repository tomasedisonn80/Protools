//! Video (picture) commands: Video track online/offline, picture offset, the movie list.
//!
//! Movies are imported with `file.import_video`; the session only references them
//! (`Session::videos`). Decoding happens in the UI (`soundcraft-video`), never in the engine.
use super::{CommandSpec, always, bad, clip_id, clip_ids_param, position_param, track_param};
use soundcraft_time::{MAX_POSITION, Range};
use soundcraft_video::{PreviewQuality, convert::ViewingSpace};

use crate::{Engine, Result, cmd};
use serde_json::{Value, json};
use soundcraft_model::{Clip, ClipContent, Session, SourceId, TrackId, TrackKind};

/// `edit.flags` key set while the Video track is offline (online is the default).
pub const OFFLINE_FLAG: &str = "video.offline";
const MAIN_TRACK_PREFIX: &str = "video.main_track.";
const EDIT_LOCK_PREFIX: &str = "video.track_edit_lock.";

const MATCH_IMPORT_RATE: &str = "video.match_import_rate";
const IMPORT_RATE: &str = "video.import_rate.fps";

pub fn matches_picture_import_rate(session: &Session) -> bool {
    session.edit.flag(MATCH_IMPORT_RATE)
}

pub fn picture_import_rate(session: &Session) -> Option<f64> {
    session.edit.values.get(IMPORT_RATE).copied().filter(|&rate| rate.is_finite() && rate > 0.0)
}

pub(crate) fn establish_picture_import_rate(session: &mut Session, rate: f64) {
    if matches_picture_import_rate(session) && picture_import_rate(session).is_none() && rate.is_finite() && rate > 0.0 {
        session.edit.values.insert(IMPORT_RATE.to_owned(), rate);
    }
}

fn configure_import_rate(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "video.import_rate";
    if let Some(value) = p.get("match") {
        let enabled = value.as_bool().ok_or_else(|| bad(ID, "`match` must be a boolean"))?;
        if matches_picture_import_rate(e.session()) != enabled {
            let s = e.session_mut();
            s.edit.set_flag(MATCH_IMPORT_RATE, enabled);
            s.edit.values.remove(IMPORT_RATE);
            if enabled && let Some(rate) = s.videos.iter().map(|video| video.frame_rate).find(|&rate| rate.is_finite() && rate > 0.0) {
                establish_picture_import_rate(s, rate);
            }
        }
    }
    Ok(json!({"match":matches_picture_import_rate(e.session()), "rate":picture_import_rate(e.session())}))
}

const RASTER_WIDTH: &str = "video.raster.width";
const RASTER_HEIGHT: &str = "video.raster.height";

fn valid_picture_raster((width, height): (u32, u32)) -> bool {
    (64..=1920).contains(&width) && (24..=1080).contains(&height) && width.is_multiple_of(2) && height.is_multiple_of(2)
}

/// The fixed square-pixel canvas shared by the Video window and rendered movie delivery.
pub fn picture_raster(session: &Session) -> Option<(u32, u32)> {
    let width = session.edit.values.get(RASTER_WIDTH).copied()?;
    let height = session.edit.values.get(RASTER_HEIGHT).copied()?;
    let size = (width as u32, height as u32);
    (valid_picture_raster(size) && f64::from(size.0) == width && f64::from(size.1) == height).then_some(size)
}

fn configure_picture_raster(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "video.picture_raster";
    let prior = picture_raster(e.session());
    let Some(value) = p.get("size") else { return Ok(json!({"size": prior})) };
    let size = if value.is_null() {
        None
    } else {
        let size = serde_json::from_value(value.clone()).map_err(|_| bad(ID, "supply a pair of integer picture dimensions"))?;
        if !valid_picture_raster(size) {
            return Err(bad(ID, "use even dimensions, from 64 to 1920 wide and 24 to 1080 high"));
        }
        Some(size)
    };
    if size != prior {
        let s = e.session_mut();
        s.edit.values.remove(RASTER_WIDTH);
        s.edit.values.remove(RASTER_HEIGHT);
        if let Some((width, height)) = size {
            s.edit.values.insert(RASTER_WIDTH.to_owned(), f64::from(width));
            s.edit.values.insert(RASTER_HEIGHT.to_owned(), f64::from(height));
        }
    }
    Ok(json!({"size":size}))
}

const PICTURE_PULL_PREFIX: &str = "video.picture_pull.";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PicturePull {
    #[default]
    #[serde(rename = "nominal")]
    Nominal,
    #[serde(rename = "up_0_1")]
    Up001,
    #[serde(rename = "down_0_1")]
    Down001,
    #[serde(rename = "24_to_25")]
    FilmTo25,
    #[serde(rename = "25_to_24")]
    From25ToFilm,
}

impl PicturePull {
    pub const ALL: [Self; 5] = [Self::Nominal, Self::Up001, Self::Down001, Self::FilmTo25, Self::From25ToFilm];

    fn flag(self) -> &'static str {
        match self {
            Self::Nominal => "video.picture_pull.nominal",
            Self::Up001 => "video.picture_pull.up_0_1",
            Self::Down001 => "video.picture_pull.down_0_1",
            Self::FilmTo25 => "video.picture_pull.24_to_25",
            Self::From25ToFilm => "video.picture_pull.25_to_24",
        }
    }

    pub fn ratio(self) -> (u32, u32) {
        match self {
            Self::Nominal => (1, 1),
            Self::Up001 => (1001, 1000),
            Self::Down001 => (1000, 1001),
            Self::FilmTo25 => (25, 24),
            Self::From25ToFilm => (24, 25),
        }
    }

    /// Apply pull to timeline time since the clip's sync-adjusted start, then add its source offset.
    pub fn source_seconds(self, delta: soundcraft_time::Samples, offset: soundcraft_time::Samples, sync: f64, sample_rate: f64) -> f64 {
        let (num, den) = self.ratio();
        let clock = (delta as f64 - sync) * f64::from(num) / f64::from(den);
        (clock + offset as f64) / sample_rate
    }
}

pub fn picture_pull(session: &Session) -> PicturePull {
    PicturePull::ALL.into_iter().find(|pull| session.edit.flag(pull.flag())).unwrap_or_default()
}

fn configure_picture_pull(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "video.picture_pull";
    if let Some(value) = p.get("rate") {
        let pull: PicturePull =
            serde_json::from_value(value.clone()).map_err(|_| bad(ID, "choose nominal, up_0_1, down_0_1, 24_to_25 or 25_to_24"))?;
        if pull != picture_pull(e.session()) {
            let s = e.session_mut();
            s.edit.flags.retain(|flag| !flag.starts_with(PICTURE_PULL_PREFIX));
            if pull != PicturePull::Nominal {
                s.edit.set_flag(pull.flag(), true);
            }
        }
    }
    let pull = picture_pull(e.session());
    Ok(json!({"rate":pull,"ratio":pull.ratio()}))
}

const VIEWER_DISPLAY_P3: &str = "video.viewer.display_p3";

pub fn picture_viewing_space(session: &Session) -> ViewingSpace {
    if session.edit.flag(VIEWER_DISPLAY_P3) { ViewingSpace::DisplayP3 } else { ViewingSpace::Srgb }
}

fn configure_picture_viewing_space(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "video.viewer_color_space";
    if let Some(value) = p.get("space") {
        let space: ViewingSpace = serde_json::from_value(value.clone()).map_err(|_| bad(ID, "choose srgb or display_p3"))?;
        if space != picture_viewing_space(e.session()) {
            e.session_mut().edit.set_flag(VIEWER_DISPLAY_P3, space == ViewingSpace::DisplayP3);
        }
    }
    Ok(json!({"space":picture_viewing_space(e.session())}))
}

const DRAFT_PREVIEW: &str = "video.preview.draft";

pub fn picture_preview_quality(session: &Session) -> PreviewQuality {
    if session.edit.flag(DRAFT_PREVIEW) { PreviewQuality::Draft } else { PreviewQuality::Full }
}

fn configure_picture_preview_quality(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "video.preview_quality";
    if let Some(value) = p.get("quality") {
        let quality: PreviewQuality = serde_json::from_value(value.clone()).map_err(|_| bad(ID, "choose full or draft"))?;
        if quality != picture_preview_quality(e.session()) {
            e.session_mut().edit.set_flag(DRAFT_PREVIEW, quality == PreviewQuality::Draft);
        }
    }
    Ok(json!({"quality":picture_preview_quality(e.session())}))
}

const START_BUFFER: &str = "video.start_buffer.frames";
pub const MAX_PICTURE_START_BUFFER: u8 = 12;

pub fn picture_start_buffer(session: &Session) -> u8 {
    session.edit.value(START_BUFFER, 0.0).clamp(0.0, f64::from(MAX_PICTURE_START_BUFFER)) as u8
}

fn configure_picture_start_buffer(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "video.start_buffer";
    if let Some(value) = p.get("frames") {
        let frames = value
            .as_u64()
            .filter(|&frames| frames <= u64::from(MAX_PICTURE_START_BUFFER))
            .ok_or_else(|| bad(ID, "choose a start buffer from 0 to 12 picture frames"))? as u8;
        if frames != picture_start_buffer(e.session()) {
            let s = e.session_mut();
            if frames == 0 {
                s.edit.values.remove(START_BUFFER);
            } else {
                s.edit.values.insert(START_BUFFER.to_owned(), f64::from(frames));
            }
        }
    }
    Ok(json!({"frames":picture_start_buffer(e.session())}))
}

/// The explicitly selected picture track, if it still exists in this session.
pub fn main_video_track(s: &Session) -> Option<TrackId> {
    s.edit
        .flags
        .iter()
        .filter_map(|flag| flag.strip_prefix(MAIN_TRACK_PREFIX)?.parse().ok().map(TrackId))
        .find(|id| s.track(*id).is_some_and(|track| track.kind == TrackKind::Video))
}

/// Whether this Video track's pictures are protected from edits.
pub fn video_edit_locked(session: &Session, track: TrackId) -> bool {
    session.edit.flag(&format!("{EDIT_LOCK_PREFIX}{}", track.0))
}

pub(crate) fn locked_picture_edit(before: &Session, after: &Session) -> Option<String> {
    before
        .edit
        .flags
        .range(EDIT_LOCK_PREFIX.to_owned()..)
        .take_while(|flag| flag.starts_with(EDIT_LOCK_PREFIX))
        .filter_map(|flag| before.track(TrackId(flag.strip_prefix(EDIT_LOCK_PREFIX)?.parse().ok()?)))
        .filter(|track| track.kind == TrackKind::Video)
        .find(|old| {
            after.track(old.id).is_none_or(|track| {
                track.kind != TrackKind::Video || track.active_playlist != old.active_playlist || track.playlists != old.playlists
            })
        })
        .map(|track| format!("Picture edits are locked on {}", track.name))
}

fn track_edit_lock(engine: &mut Engine, params: &Value) -> Result<Value> {
    const CMD: &str = "video.track_edit_lock";
    let id = track_param(engine, CMD, params, "track")?.ok_or_else(|| bad(CMD, "choose a Video track"))?;
    if engine.session().track(id).is_none_or(|track| track.kind != TrackKind::Video) {
        return Err(bad(CMD, "choose a Video track"));
    }
    let locked = video_edit_locked(engine.session(), id);
    let next = params.get("value").map_or(Some(locked), Value::as_bool).ok_or_else(|| bad(CMD, "value must be true or false"))?;
    if next != locked {
        engine.session_mut().edit.set_flag(&format!("{EDIT_LOCK_PREFIX}{}", id.0), next);
    }
    Ok(json!({"track": id, "value": next}))
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(noundo "video.picture_ltc_reference", "Reference Picture to Linear Timecode", [], None,
        "{value?: bool} — follow the selected LTC input for picture presentation", always, |e, p| {
            let key = soundcraft_model::linear_timecode_input::PICTURE_REFERENCE;
            if let Some(value) = p.get("value") {
                let value = value.as_bool().ok_or_else(|| bad("video.picture_ltc_reference", "value must be a boolean"))?;
                if value != e.session().edit.flag(key) {
                    e.session_mut().edit.set_flag(key, value);
                }
            }
            Ok(json!({"value": e.session().edit.flag(key)}))
        }),
        cmd!(noundo "video.online", "Video Track Online", ["Options"], None, "{value?: bool} (toggles when omitted) — when offline the Video window and the Video track stop decoding pictures", always, |e, p| {
            let s = e.session_mut();
            let online = p.get("value").and_then(Value::as_bool).unwrap_or(s.edit.flag(OFFLINE_FLAG));
            s.edit.set_flag(OFFLINE_FLAG, !online);
            Ok(json!({"value": online}))
        }),
        cmd!(noundo "video.main_track", "Main Picture Track", [], None,
            "{track?: video track name or ID; null restores automatic selection; omitted reads the current choice}", always, select_main_track),
        cmd!(
            "video.track_edit_lock",
            "Lock Picture Edits",
            [],
            None,
            "{track: Video track name or ID, value?: bool} — reads or sets picture edit protection",
            always,
            track_edit_lock
        ),
        cmd!(
            "video.offset",
            "Set Video Start",
            [],
            None,
            "{track?: video track (default: the first), at: position} — moves the track's video clips so the picture starts at `at` (e.g. '01:00:00:00')",
            always,
            offset
        ),
        cmd!(
            "video.extract_audio",
            "Extract Movie Audio at Clip",
            [],
            None,
            "{clip?: video clip ID (defaults to one selected video clip), track?: destination audio track ID or name (default: new track)}",
            always,
            extract_audio
        ),
        cmd!(
            "video.place_source",
            "Place Picture File",
            [],
            None,
            "{source: registered movie ID, track?: Video track ID or name (defaults to a selected Video track), at?: timeline position (defaults to the Edit selection)}",
            always,
            place_picture_source
        ),
        cmd!(
            "video.import_rate",
            "Match Imported Picture Rate",
            [],
            None,
            "{match?: bool} — match the first registered movie's nominal frame rate, or establish it on the next picture import",
            always,
            configure_import_rate
        ),
        cmd!(
            "video.picture_raster",
            "Picture Raster",
            [],
            None,
            "{size?: [width, height] | null (automatic)} — fixed Video window and rendered movie dimensions",
            always,
            configure_picture_raster
        ),
        cmd!(
            "video.picture_pull",
            "Picture Pull",
            [],
            None,
            "{rate?: nominal | up_0_1 | down_0_1 | 24_to_25 | 25_to_24} — picture monitoring speed relative to the session timeline",
            always,
            configure_picture_pull
        ),
        cmd!(
            "video.viewer_color_space",
            "Video Viewing Color Space",
            [],
            None,
            "{space?: srgb | display_p3} — output encoding of the Video window",
            always,
            configure_picture_viewing_space
        ),
        cmd!(
            "video.preview_quality",
            "Picture Preview Quality",
            [],
            None,
            "{quality?: full | draft} — draft converts a half-width, half-height preview from the same source frame",
            always,
            configure_picture_preview_quality
        ),
        cmd!(
            "video.start_buffer",
            "Picture Start Buffer",
            [],
            None,
            "{frames?: 0–12} — prepare picture frames before local playback with the Video window open",
            always,
            configure_picture_start_buffer
        ),
        cmd!(query "video.list", "Movies", [], None, "{} — lists session movies with media details, clip counts, `file_found`, and any recorded `offline` reason. \
             The top-level `online` flag reports the Video Track Online setting.", always, |e, _| {
            let s = e.session();
            let rows: Vec<Value> = s
                .videos
                .iter()
                .map(|v| {
                    let clips = s.tracks.iter().flat_map(|t| t.clips()).filter(|c| c.video_source() == Some(v.id)).count();
                    json!({"id": v.id, "name": v.name, "path": v.path, "width": v.width, "height": v.height, "frame_rate": v.frame_rate,
                        "duration": v.duration, "codec": v.codec, "clips": clips,
                        "file_found": v.offline.is_none() && crate::io::file_found(&v.path), "offline": v.offline})
                })
                .collect();
            Ok(json!({"videos": rows, "online": !s.edit.flag(OFFLINE_FLAG), "main_track": main_video_track(s)}))
        }),
    ]
}

fn place_picture_source(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "video.place_source";
    let s = e.session();
    let source = p
        .get("source")
        .and_then(Value::as_u64)
        .map(SourceId)
        .and_then(|id| s.videos.iter().find(|video| video.id == id))
        .ok_or_else(|| bad(ID, "choose an imported picture file"))?;
    let track = track_param(e, ID, p, "track")?
        .or_else(|| s.edit.selected_tracks.iter().copied().find(|&id| s.track(id).is_some_and(|track| track.kind == TrackKind::Video)))
        .and_then(|id| s.track(id))
        .filter(|track| track.kind == TrackKind::Video && track.playlist().is_some())
        .ok_or_else(|| bad(ID, "choose a Video track with an active playlist"))?;
    if video_edit_locked(s, track.id) {
        return Err(bad(ID, "unlock picture edits before placing this file"));
    }
    let at = position_param(e, ID, p, "at")?.unwrap_or(s.edit.selection.start).max(0);
    let length = crate::io::movie_clip_length(source.duration, s.sample_rate);
    let range = Range::new(at, at.saturating_add(length));
    if range.end > MAX_POSITION {
        return Err(bad(ID, "the picture extends past the timeline limit"));
    }
    if track.clips().iter().any(|clip| clip.range().overlaps(&range)) {
        return Err(bad(ID, "the selected track already has picture at this position"));
    }
    let track = track.id;
    let source_id = source.id;
    let name = std::path::Path::new(&source.name).file_stem().and_then(std::ffi::OsStr::to_str).unwrap_or(&source.name).to_owned();
    let s = e.session_mut();
    let clip = s.new_clip_id();
    crate::edit::place_clip(s, track, Clip::video(clip, name, source_id, 0, at, length));
    Ok(json!({"clip": clip, "track": track, "source": source_id, "start": at, "length": length}))
}

fn extract_audio(e: &mut Engine, p: &Value) -> Result<Value> {
    const CMD: &str = "video.extract_audio";
    let destination = track_param(e, CMD, p, "track")?;
    let s = e.session();
    let id = if p.get("clip").is_some() {
        clip_id(p, CMD)?
    } else {
        let mut selected = clip_ids_param(e, p).into_iter().filter(|id| s.find_clip(*id).is_some_and(|(_, c)| c.is_video()));
        match (selected.next(), selected.next()) {
            (Some(id), None) => id,
            _ => return Err(bad(CMD, "select one video clip")),
        }
    };
    let (_, clip) = s.find_clip(id).ok_or_else(|| bad(CMD, "no such video clip"))?;
    let ClipContent::Video { source, offset } = clip.content else { return Err(bad(CMD, "select a video clip")) };
    let movie = s.video(source).ok_or_else(|| bad(CMD, "the video clip has no movie source"))?;
    if let Some(why) = &movie.offline {
        return Err(bad(CMD, format!("movie is offline: {why}")));
    }
    if let Some(track) = destination.and_then(|id| s.track(id)) {
        if track.kind != TrackKind::Audio {
            return Err(bad(CMD, "movie audio goes on an audio track"));
        }
        if track.clips().iter().any(|c| c.range().overlaps(&clip.range())) {
            return Err(bad(CMD, "the destination track already has a clip at this position"));
        }
    }
    let path = movie.path.clone();
    let name = format!("{} Audio", clip.name);
    let (at, length) = (clip.start, clip.length);
    let audio = crate::io::movie_audio_for_clip(&path, s.sample_rate, offset, length)?;
    let s = e.session_mut();
    let channels = audio.num_channels();
    let source = crate::io::add_source(s, &format!("{name}.wav"), audio, None, soundcraft_model::FileFormat::Wav);
    let track = destination.unwrap_or_else(|| {
        let track = s.add_track(TrackKind::Audio, soundcraft_model::ChannelFormat::for_channels(usize::from(channels)), Some(&name));
        crate::no_input::assign_first_input(s, track)
    });
    let clip = s.new_clip_id();
    crate::edit::place_clip(s, track, soundcraft_model::Clip::audio(clip, name, source, offset, at, length));
    Ok(json!({"track": track, "clip": clip, "source": source, "source_offset": offset, "start": at, "length": length, "channels": channels}))
}

fn select_main_track(e: &mut Engine, p: &Value) -> Result<Value> {
    const CMD: &str = "video.main_track";
    if let Some(value) = p.get("track") {
        let selected = if value.is_null() { None } else { track_param(e, CMD, p, "track")? };
        if let Some(track) = selected.and_then(|id| e.session().track(id))
            && track.kind != TrackKind::Video
        {
            return Err(bad(CMD, format!("`{}` is not a Video track", track.name)));
        }
        let s = e.session_mut();
        s.edit.flags.retain(|flag| !flag.starts_with(MAIN_TRACK_PREFIX));
        if let Some(id) = selected {
            s.edit.set_flag(&format!("{MAIN_TRACK_PREFIX}{}", id.0), true);
        }
    }
    Ok(json!({"track": main_video_track(e.session())}))
}

fn offset(e: &mut Engine, p: &Value) -> Result<Value> {
    let at = position_param(e, "video.offset", p, "at")?.ok_or_else(|| bad("video.offset", "`at` required"))?.max(0);
    let track = match track_param(e, "video.offset", p, "track")? {
        Some(t) => t,
        None => e
            .session()
            .tracks
            .iter()
            .find(|t| t.kind == TrackKind::Video)
            .map(|t| t.id)
            .ok_or_else(|| bad("video.offset", "the session has no Video track"))?,
    };
    let s = e.session_mut();
    let tr = s.track_mut(track).ok_or_else(|| bad("video.offset", "no such track"))?;
    if tr.kind != TrackKind::Video {
        return Err(bad("video.offset", format!("`{}` is not a Video track", tr.name)));
    }
    let Some(pl) = tr.playlist_mut() else { return Err(bad("video.offset", "the track has no playlist")) };
    let first = pl.clips.iter().filter(|c| matches!(c.content, ClipContent::Video { .. })).map(|c| c.start).min();
    let Some(first) = first else { return Err(bad("video.offset", "the Video track has no clips")) };
    let delta = at.saturating_sub(first);
    for c in &mut pl.clips {
        c.start = c.start.saturating_add(delta).clamp(0, MAX_POSITION);
    }
    pl.sort();
    Ok(json!({"track": track, "start": at, "moved_by": delta}))
}

#[cfg(test)]
mod tests {
    use crate::Engine;
    use serde_json::json;
    use soundcraft_model::{ChannelFormat, Clip, ClipContent, SourceId, TrackKind, VideoSource};

    fn video_engine() -> (Engine, soundcraft_model::TrackId) {
        let mut e = Engine::default();
        let s = e.session_mut();
        let t = s.add_track(TrackKind::Video, ChannelFormat::Mono, None);
        let vid = SourceId(s.alloc());
        s.videos.push(VideoSource {
            id: vid,
            name: "m.mov".into(),
            path: "/nonexistent/m.mov".into(),
            width: 64,
            height: 48,
            frame_rate: 24.0,
            duration: 2.0,
            codec: "h264".into(),
            offline: None,
        });
        let c = s.new_clip_id();
        crate::edit::place_clip(s, t, Clip::video(c, "m", vid, 0, 1000, 96_000));
        (e, t)
    }

    #[test]
    fn importing_with_a_picture_rate_match_rejects_mismatches_before_editing() {
        struct Files(std::path::PathBuf);
        impl Drop for Files {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        // Original generated films with independent 24 and 25 fps clocks.
        let folder = Files(crate::autosave::create_unique_folder(&std::env::temp_dir(), "sc-picture-rate-match").unwrap());
        let reference = folder.0.join("24.mp4");
        let other = folder.0.join("25.mov");
        std::fs::write(&reference, soundcraft_video::synth::h264_mp4(10, 1).unwrap()).unwrap();
        std::fs::write(&other, soundcraft_video::synth::prores_mov(8).unwrap()).unwrap();
        let mut engine = Engine::default();
        engine.session_mut().frame_rate = soundcraft_time::FrameRate::Fps29_97Drop;
        assert!(engine.execute("video.import_rate", &json!({"match":true})).unwrap()["rate"].is_null());
        engine.execute("file.import_video", &json!({"path":reference,"at":800,"import_audio":false})).unwrap();
        assert_eq!(engine.execute("video.import_rate", &json!({})).unwrap()["rate"], 24.0);
        let before = engine.session_arc();
        let message = engine.execute("file.import_video", &json!({"path":other,"at":24000})).unwrap_err().to_string();
        assert!(message.contains("25.000000 fps") && message.contains("24.000000 fps"), "{message}");
        assert_eq!(engine.session().tracks, before.tracks);
        assert_eq!(engine.session().videos, before.videos);
        assert_eq!(engine.session().sources, before.sources);

        let session = folder.0.join("matched.scraft");
        engine.execute("session.save_as", &json!({"path":session})).unwrap();
        let mut reopened = Engine::default();
        crate::io::open_session(&mut reopened, &session).unwrap();
        assert_eq!(reopened.execute("video.import_rate", &json!({})).unwrap(), json!({"match":true,"rate":24.0}));
        reopened.execute("file.import_video", &json!({"path":reference,"at":48_000,"import_audio":false})).unwrap();
        assert_eq!(reopened.session().frame_rate, soundcraft_time::FrameRate::Fps29_97Drop);
        reopened.execute("video.import_rate", &json!({"match":false})).unwrap();
        reopened.execute("file.import_video", &json!({"path":other,"at":96_000,"import_audio":false})).unwrap();
    }

    #[test]
    fn viewer_color_space_round_trips_without_editing_the_picture() {
        use soundcraft_video::convert::ViewingSpace;
        struct Files(std::path::PathBuf);
        impl Drop for Files {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let folder = Files(crate::autosave::create_unique_folder(&std::env::temp_dir(), "sc-view-color").unwrap());
        let (mut e, track) = video_engine();
        let clips = e.session().track(track).unwrap().clips().to_vec();
        assert_eq!(e.execute("video.viewer_color_space", &json!({})).unwrap()["space"], "srgb");
        e.execute("video.viewer_color_space", &json!({"space":"display_p3"})).unwrap();
        assert_eq!(super::picture_viewing_space(e.session()), ViewingSpace::DisplayP3);
        assert!(e.execute("video.viewer_color_space", &json!({"space":"unsupported"})).is_err());
        assert_eq!(e.session().track(track).unwrap().clips(), clips);
        let path = folder.0.join("Display P3.scraft");
        e.execute("session.save_as", &json!({"path":path})).unwrap();
        let mut reopened = Engine::default();
        crate::io::open_session(&mut reopened, &path).unwrap();
        assert_eq!(reopened.execute("video.viewer_color_space", &json!({})).unwrap()["space"], "display_p3");
    }

    #[test]
    fn picture_pull_uses_exact_clock_ratios_at_the_trimmed_source_anchor() {
        use super::PicturePull;
        let mut e = Engine::default();
        let sync = 480.0;
        let rate = 48_000.0;
        let trim = 9_600;
        for (key, ratio) in [("up_0_1", (1001, 1000)), ("down_0_1", (1000, 1001)), ("24_to_25", (25, 24)), ("25_to_24", (24, 25))] {
            let result = e.execute("video.picture_pull", &json!({"rate":key})).unwrap();
            assert_eq!(result["ratio"], json!(ratio));
            let pull = super::picture_pull(e.session());
            assert_eq!(pull.source_seconds(480, trim, sync, rate), 0.2);
            let actual = pull.source_seconds(2_400_480, trim, sync, rate);
            let expected = 50.0 * f64::from(ratio.0) / f64::from(ratio.1) + 0.2;
            assert!((actual - expected).abs() < 1e-10);
        }
        let prior = super::picture_pull(e.session());
        assert!(e.execute("video.picture_pull", &json!({"rate":"unknown"})).is_err());
        assert_eq!(super::picture_pull(e.session()), prior);
        e.execute("video.picture_pull", &json!({"rate":"nominal"})).unwrap();
        assert_eq!(super::picture_pull(e.session()), PicturePull::Nominal);
        assert_eq!(PicturePull::Nominal.source_seconds(2_400_480, trim, sync, rate), 50.2);
        assert!(e.undo());
        assert_eq!(super::picture_pull(e.session()), prior);
    }

    #[test]
    fn offset_moves_the_picture_and_undoes() {
        let (mut e, t) = video_engine();
        e.execute("video.offset", &json!({"at": 48_000})).unwrap();
        assert_eq!(e.session().track(t).unwrap().clips()[0].start, 48_000);
        e.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(e.session().track(t).unwrap().clips()[0].start, 1000);
        assert!(e.execute("video.offset", &json!({})).is_err());
        let a = e.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("A"));
        assert!(e.execute("video.offset", &json!({"track": a.0, "at": 0})).is_err());
        assert!(e.execute("video.offset", &json!({"at": i64::MAX})).is_ok());
    }

    #[test]
    fn online_toggles_and_list_reports_missing_files() {
        let (mut e, _) = video_engine();
        assert_eq!(e.execute("video.online", &json!({})).unwrap()["value"], false);
        assert_eq!(e.execute("video.online", &json!({})).unwrap()["value"], true);
        assert_eq!(e.execute("video.online", &json!({"value": false})).unwrap()["value"], false);
        let l = e.execute("video.list", &json!({})).unwrap();
        assert_eq!(l["online"], false);
        assert_eq!(l["videos"][0]["file_found"], false);
        assert_eq!(l["videos"][0]["clips"], 1);
    }

    #[test]
    fn video_clips_are_silent_in_the_mix() {
        let (mut e, t) = video_engine();
        assert!(matches!(e.session().track(t).unwrap().clips()[0].content, ClipContent::Video { .. }));
        e.session_mut().add_track(TrackKind::Master, ChannelFormat::Stereo, None);
        let dir = std::env::temp_dir().join(format!("sc-video-bounce-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("mix.wav");
        e.execute("file.bounce_mix", &json!({"path": out.to_string_lossy(), "start": 0, "end": 96_000, "dither": false})).unwrap();
        let (_, buf) = craft_audio::decode(&std::fs::read(&out).unwrap(), Some("wav")).unwrap();
        assert!(buf.channels.iter().flatten().all(|x| *x == 0.0));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn placing_a_registered_picture_file_reuses_its_full_source_without_importing_audio() {
        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        // Original raster and mono PCM generated by the in-tree writer.
        let movie = Fixture(std::env::temp_dir().join(format!("sc-picture-reuse-{}.mov", std::process::id())));
        std::fs::write(&movie.0, soundcraft_video::synth::mjpeg_pcm_mov(5).unwrap()).unwrap();
        let mut engine = Engine::default();
        let imported = engine.execute("file.import_video", &json!({"path":movie.0})).unwrap();
        let source = SourceId(imported["video"]["source"].as_u64().unwrap());
        let original = soundcraft_model::TrackId(imported["video"]["track"].as_u64().unwrap());
        let audio = soundcraft_model::TrackId(imported["audio"]["track"].as_u64().unwrap());
        let length = engine.session().track(original).unwrap().clips()[0].length;
        let destination = engine.session_mut().add_track(TrackKind::Video, ChannelFormat::Mono, Some("Another cut"));
        let audio_before = engine.session().track(audio).unwrap().clone();
        let sources = engine.session().sources.len();

        assert!(engine.execute("video.place_source", &json!({"source":source,"track":audio,"at":12345})).is_err());
        assert!(engine.execute("video.place_source", &json!({"source":source,"track":original,"at":0})).is_err());
        let placed = engine.execute("video.place_source", &json!({"source":source,"track":destination,"at":12345})).unwrap();
        let s = engine.session();
        let [clip] = s.track(destination).unwrap().clips() else { panic!("expected one new picture edit") };
        assert_eq!(Some(source), clip.video_source());
        assert_eq!((clip.start, clip.source_offset(), clip.length), (12345, 0, length));
        assert_ne!(placed["clip"], imported["video"]["clip"]);
        assert_eq!(s.videos.len(), 1);
        assert_eq!(s.sources.len(), sources);
        assert_eq!(s.track(audio).unwrap(), &audio_before);
        assert!(engine.undo());
        assert!(engine.session().track(destination).unwrap().clips().is_empty());
    }

    #[test]
    fn replacing_picture_changes_only_the_active_playlist_and_undo_restores_the_cut() {
        struct Files(std::path::PathBuf);
        impl Drop for Files {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        // Three original synthetic clips. The replacement also contains generated audio.
        let folder = Files(crate::autosave::create_unique_folder(&std::env::temp_dir(), "sc-picture-replace-test").unwrap());
        let names = ["First cut", "Alternate cut", "New cut"];
        let paths = names.map(|name| folder.0.join(format!("{name}.mov")));
        for (index, path) in paths.iter().enumerate() {
            std::fs::write(path, soundcraft_video::synth::mjpeg_pcm_mov(3 + index).unwrap()).unwrap();
        }
        let mut e = Engine::default();
        let picture = e.session_mut().add_track(TrackKind::Video, ChannelFormat::Mono, Some("Picture"));
        let reference = e.session_mut().add_track(TrackKind::Video, ChannelFormat::Mono, Some("Reference"));
        e.execute("file.import_video", &json!({"path":paths[0],"track":picture,"import_audio":false})).unwrap();
        e.execute("track.playlist_new", &json!({"track":picture,"name":"Alternate"})).unwrap();
        e.execute("file.import_video", &json!({"path":paths[1],"track":picture,"at":48_000,"import_audio":false})).unwrap();
        e.execute("track.playlist_select", &json!({"track":picture,"index":0})).unwrap();
        e.execute("file.import_video", &json!({"path":paths[1],"track":reference,"import_audio":false})).unwrap();
        let original = e.session().track(picture).unwrap().clone();
        let other = e.session().track(reference).unwrap().clone();
        let new = json!({"path":paths[2],"at":4321,"track":picture,"replace_playlist":true});
        assert!(e.execute("file.import_video", &json!({"path":paths[2],"replace_playlist":true})).is_err());
        std::fs::write(folder.0.join("broken.mov"), b"not a movie").unwrap();
        assert!(e.execute("file.import_video", &json!({"path":folder.0.join("broken.mov"),"track":picture,"replace_playlist":true})).is_err());
        assert_eq!(e.session().track(picture).unwrap(), &original);
        e.execute("video.track_edit_lock", &json!({"track":picture,"value":true})).unwrap();
        assert!(e.execute("file.import_video", &new).is_err());
        assert_eq!(e.session().track(picture).unwrap(), &original);
        e.execute("video.track_edit_lock", &json!({"track":picture,"value":false})).unwrap();

        let history = e.undo_history().len();
        let result = e.execute("file.import_video", &new).unwrap();
        assert!(result["audio"].is_null());
        assert_eq!(e.session().tracks.len(), 2);
        let replacement = e.session().track(picture).unwrap();
        assert_eq!(replacement.active_playlist, original.active_playlist);
        assert_eq!(replacement.playlists[0].name, original.playlists[0].name);
        assert_eq!(replacement.playlists[1], original.playlists[1]);
        assert_eq!(replacement.clips().len(), 1);
        assert_eq!((replacement.clips()[0].name.as_str(), replacement.clips()[0].start), ("New cut", 4321));
        assert_eq!(e.session().track(reference).unwrap(), &other);
        assert_eq!(e.undo_history().len(), history + 1);
        assert!(e.undo());
        assert_eq!(e.session().track(picture).unwrap(), &original);
    }

    #[test]
    fn embedded_movie_timecode_maps_source_frames_to_an_exact_project_sample() {
        // An original numbered-frame movie with source label 01:01:00;02 at 30000/1001.
        let dir = crate::autosave::create_unique_folder(&std::env::temp_dir(), "sc-picture-timecode-test").unwrap();
        struct Files(std::path::PathBuf);
        impl Drop for Files {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let dir = Files(dir);
        let picture = dir.0.join("timestamped.mov");
        let unstamped = dir.0.join("without-timecode.mov");
        let code = soundcraft_video::isobmff::TimecodeConfig {
            flags: 1,
            timescale: 30_000,
            frame_duration: 1001,
            frames_per_second: 30,
            ..Default::default()
        };
        std::fs::write(&picture, soundcraft_video::synth::mjpeg_timecode_mov(5, code, 109_692).unwrap()).unwrap();
        std::fs::write(&unstamped, soundcraft_video::synth::mjpeg_mov(3).unwrap()).unwrap();
        let mut e = Engine::default();
        e.session_mut().timecode_start = e.session().sample_rate.samples(3600.0);
        e.session_mut().frame_rate = soundcraft_time::FrameRate::Fps25;
        assert!(e.execute("file.import_video", &json!({"path":unstamped,"movie_timecode":true})).is_err());
        assert!(e.execute("file.import_video", &json!({"path":picture,"movie_timecode":true,"at":0})).is_err());
        assert!(e.session().tracks.is_empty());

        let result = e.execute("file.import_video", &json!({"path":picture,"movie_timecode":true,"import_audio":false})).unwrap();
        let expected = 2_882_707;
        assert_eq!(result["video"]["start"], expected);
        let id = serde_json::from_value(result["video"]["clip"].clone()).unwrap();
        assert_eq!(e.session().find_clip(id).unwrap().1.start, expected);
        assert_eq!(e.session().frame_rate, soundcraft_time::FrameRate::Fps25);
        let result = e.execute("file.import_video", &json!({"path":picture,"at":10_025,"import_audio":false})).unwrap();
        let id = serde_json::from_value(result["video"]["clip"].clone()).unwrap();
        assert_eq!(e.session().find_clip(id).unwrap().1.start, 10_025);

        e.session_mut().timecode_start = e.session().sample_rate.samples(3700.0);
        let current = e.session().videos.len();
        assert!(e.execute("file.import_video", &json!({"path":picture,"movie_timecode":true,"import_audio":false})).is_err());
        assert_eq!(e.session().videos.len(), current);
    }

    #[test]
    fn batch_picture_import_preserves_order_and_exact_gaps_in_one_undo() {
        // Original numbered fixtures use the in-tree MJPEG writer, with varying frame counts.
        struct Files(std::path::PathBuf);
        impl Drop for Files {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let folder = Files(std::env::temp_dir().join(format!("sc-batch-picture-engine-{}", std::process::id())));
        std::fs::create_dir_all(&folder.0).unwrap();
        let paths: Vec<_> = [("3", 4), ("1", 7), ("2", 3)]
            .iter()
            .map(|(number, frames)| {
                let path = folder.0.join(format!("{number}.mov"));
                std::fs::write(&path, soundcraft_video::synth::mjpeg_mov(*frames).unwrap()).unwrap();
                path
            })
            .collect();
        let mut e = Engine::default();
        let first = e.session_mut().add_track(TrackKind::Video, ChannelFormat::Mono, Some("Original lane"));
        let destination = e.session_mut().add_track(TrackKind::Video, ChannelFormat::Mono, Some("Picture sequence"));
        let at = 11_025;
        let options = json!({"paths": paths,"at": at, "gap":{"seconds":1}, "track": destination,"import_audio":false});
        let result = e.execute("file.import_video", &options).unwrap();
        let imported = result["imports"].as_array().unwrap();
        assert_eq!(imported.len(), paths.len());
        let s = e.session();
        let clips = s.track(destination).unwrap().clips();
        assert_eq!(clips.iter().map(|clip| clip.name.as_str()).collect::<Vec<_>>(), ["3", "1", "2"]);
        assert_eq!(clips[0].start, at);
        let gap = s.sample_rate.samples(1.0);
        for window in clips.windows(2) {
            assert_eq!(window[1].start - window[0].range().end, gap);
        }
        assert!(s.track(first).unwrap().clips().is_empty());
        for (clip, (path, frames)) in clips.iter().zip(paths.iter().zip([4, 7, 3])) {
            let video = s.videos.iter().find(|video| Some(video.id) == clip.video_source()).unwrap();
            assert_eq!(std::path::Path::new(&video.path), path);
            let movie = soundcraft_video::Movie::open(std::sync::Arc::<[u8]>::from(std::fs::read(path).unwrap())).unwrap();
            assert_eq!(movie.info().frame_count, frames);
            assert_eq!(clip.length, s.sample_rate.samples(movie.info().duration));
        }
        assert_eq!(e.undo_history().len(), 1);
        assert!(e.undo());
        assert!(e.session().track(destination).unwrap().clips().is_empty());
        assert!(e.session().videos.is_empty());

        let mut invalid = options;
        invalid["paths"][1] = json!(folder.0.join("missing.mov"));
        assert!(e.execute("file.import_video", &invalid).is_err());
        assert!(e.session().track(destination).unwrap().clips().is_empty());
        assert!(e.session().videos.is_empty());
        assert!(!e.can_undo());

        // An occupied lane may fit the first clip but collide with a later clip. Automatic
        // placement keeps the batch on one lane and leaves the occupied lane alone.
        e.execute("file.import_video", &json!({"path": paths[1], "at": 90_000, "track": first, "import_audio": false})).unwrap();
        let before = e.session().track(first).unwrap().clips().to_vec();
        e.execute("file.import_video", &json!({"paths": paths, "at": 0, "gap":{"seconds":1}, "import_audio":false})).unwrap();
        assert_eq!(e.session().track(first).unwrap().clips(), before);
        assert_eq!(e.session().track(destination).unwrap().clips().len(), 3);
    }

    #[test]
    fn import_video_adds_a_video_track_and_survives_save_and_open() {
        let dir = std::env::temp_dir().join(format!("sc-video-import-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let movie = dir.join("picture.mp4");
        std::fs::write(&movie, soundcraft_video::synth::h264_mp4(30, 10).unwrap()).unwrap();
        let mut e = Engine::default();
        let r = e.execute("file.import_video", &json!({"path": movie.to_string_lossy(), "at": 4800})).unwrap();
        assert!(r["audio"].is_null() && r["audio_error"].is_string(), "{r}");
        let s = e.session();
        assert_eq!(s.tracks[0].kind, TrackKind::Video);
        let clip = s.tracks[0].clips()[0].clone();
        assert_eq!((clip.start, clip.length), (4800, 60_000));
        let v = s.video(clip.video_source().unwrap()).unwrap().clone();
        assert_eq!((v.width, v.height, v.codec.as_str()), (64, 48, "h264"));
        assert!((v.frame_rate - 24.0).abs() < 1e-9);
        // A second import does not overlap: it goes onto the same Video track after the first.
        e.execute("file.import_video", &json!({"path": movie.to_string_lossy(), "at": 96_000})).unwrap();
        assert_eq!(e.session().tracks.iter().filter(|t| t.kind == TrackKind::Video).count(), 1);
        e.execute("edit.undo", &json!({})).unwrap();
        // Save, reopen: the clip and the movie reference round-trip; nothing is missing.
        let sess = dir.join("s.scraft");
        e.execute("session.save_as", &json!({"path": sess.to_string_lossy()})).unwrap();
        let mut e2 = Engine::default();
        let missing = crate::io::open_session(&mut e2, &sess).unwrap();
        assert!(missing.is_empty(), "{missing:?}");
        assert_eq!(e2.session().tracks[0].clips()[0], clip);
        assert_eq!(e2.session().videos, e.session().videos);
        // Movie moved next to the session's "Video Files" folder: relinked on open.
        std::fs::create_dir_all(dir.join("Video Files")).unwrap();
        std::fs::rename(&movie, dir.join("Video Files").join("picture.mp4")).unwrap();
        let mut e3 = Engine::default();
        assert!(crate::io::open_session(&mut e3, &sess).unwrap().is_empty());
        assert!(e3.session().videos[0].path.contains("Video Files"));
        // Movie gone: the session still opens and reports it.
        std::fs::remove_file(dir.join("Video Files").join("picture.mp4")).unwrap();
        let mut e4 = Engine::default();
        let missing = crate::io::open_session(&mut e4, &sess).unwrap();
        assert!(missing.iter().any(|m| m.contains("picture.mp4")), "{missing:?}");
        assert!(e4.messages.iter().any(|m| m.contains("missing media")));
        assert_eq!(e4.session().tracks[0].clips().len(), 1);
        // Neither picture nor audio: an error, and nothing changes.
        let junk = dir.join("junk.mov");
        std::fs::write(&junk, b"not a movie at all").unwrap();
        let before = e4.session().tracks.len();
        assert!(e4.execute("file.import_video", &json!({"path": junk.to_string_lossy()})).is_err());
        assert_eq!(e4.session().tracks.len(), before);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn movie_import_can_keep_only_picture_and_use_a_second_video_track() {
        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        let movie = Fixture(std::env::temp_dir().join(format!("sc-picture-only-import-{}.mov", std::process::id())));
        std::fs::write(&movie.0, soundcraft_video::synth::mjpeg_pcm_mov(4).unwrap()).unwrap();

        let mut default = Engine::default();
        let result = default.execute("file.import_video", &json!({"path": movie.0})).unwrap();
        assert!(result["video"]["info"]["has_audio"].as_bool().unwrap());
        assert!(default.session().tracks.iter().any(|track| track.kind == TrackKind::Audio), "{result}");

        let mut e = Engine::default();
        let first = e.session_mut().add_track(TrackKind::Video, ChannelFormat::Mono, Some("First picture"));
        let second = e.session_mut().add_track(TrackKind::Video, ChannelFormat::Mono, Some("Second picture"));
        let at = 48_000;
        let result = e.execute("file.import_video", &json!({"path": movie.0, "at": at, "track": "Second picture", "import_audio": false})).unwrap();
        assert_eq!(result["video"]["track"], second.0);
        assert!(result["audio"].is_null() && result["audio_error"].is_null(), "{result}");
        assert_eq!(e.session().tracks.len(), 2);
        assert!(e.session().track(first).unwrap().clips().is_empty());
        let clips = e.session().track(second).unwrap().clips();
        assert_eq!(clips.len(), 1);
        assert_eq!(clips[0].start, at);
        assert!(clips[0].video_source().is_some());

        // An occupied destination is rejected before the default audio import can add a track.
        assert!(e.execute("file.import_video", &json!({"path": movie.0, "at": at, "track": second.0})).is_err());
        assert_eq!(e.session().tracks.len(), 2);
        assert_eq!(e.session().videos.len(), 1);
        assert_eq!(e.session().track(second).unwrap().clips().len(), 1);
        e.execute("edit.undo", &json!({})).unwrap();
        assert!(e.session().videos.is_empty());
        assert!(e.session().track(second).unwrap().clips().is_empty());
    }

    #[test]
    fn extracted_movie_audio_uses_the_current_picture_offset_range_and_requested_track() {
        let dir = crate::autosave::create_unique_folder(&std::env::temp_dir(), "sc-extracted-movie").unwrap();
        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let fixture = Fixture(dir);
        let path = fixture.0.join("Speech Scene.mov");
        let bytes = soundcraft_video::synth::mjpeg_pcm_mov(8).unwrap();
        std::fs::write(&path, &bytes).unwrap();
        let mut e = Engine::default();
        let import = e.execute("file.import_video", &json!({"path": path, "import_audio":false})).unwrap();
        let id = soundcraft_model::ClipId(import["video"]["clip"].as_u64().unwrap());
        e.execute("edit.trim_clip", &json!({"clip":id,"start":6_137,"end":14_201})).unwrap();
        e.execute("edit.move_clips", &json!({"clip":id,"to":37_022})).unwrap();
        let picture = e.session().find_clip(id).unwrap().1.clone();
        let route = e.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Dialogue"));
        let extraction = e.execute("video.extract_audio", &json!({"clip":id,"track":"Dialogue"})).unwrap();
        assert_eq!(extraction["track"], route.0);
        let audio = &e.session().track(route).unwrap().clips()[0];
        let ClipContent::Audio { source, offset, .. } = audio.content else { panic!("expected an extracted audio clip") };
        assert_eq!(audio.range(), picture.range());
        assert_eq!(offset, extraction["source_offset"].as_i64().unwrap());
        assert_eq!(offset, 6_137);
        let (_, pcm) = craft_audio::decode(&bytes, Some("mov")).unwrap();
        let expected = soundcraft_dsp::offline::resample(&pcm.channels, pcm.sample_rate, e.session().sample_rate.hz());
        let excerpt = offset as usize..(offset + audio.length) as usize;
        let actual = &e.session().pool.get(source).unwrap().buffer.channels[0][excerpt.clone()];
        assert_eq!(actual, &expected[0][excerpt]);
        assert_ne!(actual, &expected[0][..audio.length as usize]);
        assert!(e.execute("video.extract_audio", &json!({"clip":id,"track":route})).is_err());
        assert_eq!(e.session().sources.len(), 1);
        assert_eq!(e.session().find_clip(id).unwrap().1, &picture);
        e.execute("edit.undo", &json!({})).unwrap();
        assert!(e.session().track(route).unwrap().clips().is_empty());
    }
}
