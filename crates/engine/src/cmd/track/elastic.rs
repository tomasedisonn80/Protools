//! Resolving already-authored Elastic timing when disabling a track's processing.
use crate::cmd::clip::{forget_rendered_warp, warp_original};
use crate::cmd::clip_tempo::{declared_clip_tempo, store_declaration, valid_declared_tempo};
use crate::cmd::{bad, str_param, tracks_required};
use crate::edit::{clip_needs_elastic_resolution, elastic_key};
use crate::{Engine, Result, io};
use serde_json::{Value, json};
use soundcraft_model::{Clip, ClipContent, FileFormat, Session, TrackId};
use soundcraft_time::to_samples;

const COMMAND: &str = "track.elastic";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Timing {
    Keep,
    Revert,
}

pub(super) fn set(e: &mut Engine, p: &Value) -> Result<Value> {
    let tracks = tracks_required(e, COMMAND, p)?;
    let algorithm = str_param(p, "algorithm").filter(|value| *value != "none");
    let timing = match p.get("on_disable") {
        None => None,
        Some(_) if algorithm.is_some() => return Err(bad(COMMAND, "timing can only be resolved when disabling Elastic Audio")),
        Some(value) => match value.as_str() {
            Some("keep") => Some(Timing::Keep),
            Some("revert") => Some(Timing::Revert),
            _ => return Err(bad(COMMAND, "choose keep or revert for on_disable")),
        },
    };

    let s = e.session_mut();
    for id in tracks {
        if let Some(timing) = timing {
            resolve_track(s, id, timing)?;
        }
        if algorithm != Some("polyphonic") && soundcraft_model::elastic_playback::realtime(s, id) {
            crate::cmd::clip_warp::live::switch(s, id, false, COMMAND)?;
        }
        if let Some(track) = s.track_mut(id) {
            track.elastic = algorithm.map(str::to_owned);
        }
    }
    Ok(json!({"algorithm": algorithm}))
}

fn resolve_track(s: &mut Session, id: TrackId, timing: Timing) -> Result<()> {
    let Some(track) = s.track(id) else { return Ok(()) };
    let playlist_count = track.playlists.len();
    for index in 0..playlist_count {
        let Some(playlist) = s.track(id).and_then(|track| track.playlists.get(index)) else { continue };
        if !playlist.clips.iter().any(|clip| clip_needs_elastic_resolution(s, clip)) {
            continue;
        }
        let mut resolved = playlist.clips.clone();
        for clip in &mut resolved {
            if clip_needs_elastic_resolution(s, clip) {
                resolve_clip(s, clip, timing)?;
            }
        }
        if let Some(playlist) = s.track_mut(id).and_then(|track| track.playlists.get_mut(index)) {
            if timing == Timing::Revert {
                check_restored_space(&playlist.clips, &resolved)?;
            }
            playlist.clips = resolved;
        }
    }
    Ok(())
}

fn resolve_clip(s: &mut Session, clip: &mut Clip, timing: Timing) -> Result<()> {
    if clip.edit_locked {
        return Err(bad(COMMAND, format!("unlock `{}` to resolve its Elastic timing", clip.name)));
    }
    let length_key = format!("clip.len0.{}", clip.id.0);
    match timing {
        Timing::Keep => {
            return keep_timing(s, clip, COMMAND);
        }
        Timing::Revert => {
            restore_timing(s, clip, &length_key)?;
            clip.clamp_fades();
        }
    }
    clip.stretch = 1.0;
    forget_rendered_warp(s, clip.id);
    s.edit.values.remove(&length_key);
    Ok(())
}

pub(in crate::cmd) fn keep_timing(s: &mut Session, clip: &mut Clip, command: &str) -> Result<()> {
    bake_live_timing(s, clip, command)?;
    if let Some(bpm) = declared_clip_tempo(s, clip.id) {
        let ratio = s.edit.value(&elastic_key(clip.id, "ratio"), 1.0) * clip.stretch;
        let rendered_bpm = bpm / ratio;
        store_declaration(s, clip.id, Some(rendered_bpm).filter(|value| valid_declared_tempo(*value)));
    }
    clip.stretch = 1.0;
    forget_rendered_warp(s, clip.id);
    s.edit.values.remove(&format!("clip.len0.{}", clip.id.0));
    Ok(())
}

fn bake_live_timing(s: &mut Session, clip: &mut Clip, command: &str) -> Result<()> {
    if soundcraft_model::elastic_playback::PlaybackPlan::for_clip(s, clip).is_some() {
        return crate::cmd::clip_warp::live::print(s, clip, command);
    }
    let ClipContent::Audio { source, offset } = clip.content else { return Ok(()) };
    let audio = s.pool.get(source).ok_or_else(|| bad(command, format!("audio for `{}` is unavailable", clip.name)))?;
    if clip.stretch == 1.0 {
        return Ok(());
    }
    io::refuse_longer(s, command, &clip.name, "keep Elastic timing", clip.length, io::render_limit(audio.buffer.channels.len()))?;
    let channels = audio.buffer.channels.iter().map(|source| soundcraft_mix::render_clip_source_channel(source, clip, offset)).collect();
    let pcm = craft_audio::AudioBuffer { sample_rate: s.sample_rate.hz(), channels };
    clip.content = ClipContent::Audio { source: io::add_source(s, &format!("{}-Timing", clip.name), pcm, None, FileFormat::Wav), offset: 0 };
    Ok(())
}

fn restore_timing(s: &Session, clip: &mut Clip, length_key: &str) -> Result<()> {
    if let Some(restored) = crate::cmd::clip_warp::restored(s, clip, COMMAND)? {
        *clip = restored;
    } else if s.edit.values.contains_key(&elastic_key(clip.id, "src")) {
        let (source, offset, length) = warp_original(s, clip.id)
            .filter(|(source, _, _)| s.pool.get(*source).is_some())
            .ok_or_else(|| bad(COMMAND, format!("original audio for `{}` is unavailable", clip.name)))?;
        clip.content = ClipContent::Audio { source, offset };
        clip.length = length.max(1);
    } else if let Some(&length) = s.edit.values.get(length_key) {
        clip.length = to_samples(length).max(1);
    }
    Ok(())
}

fn check_restored_space(before: &[Clip], after: &[Clip]) -> Result<()> {
    for (index, (old, new)) in before.iter().zip(after).enumerate().filter(|(_, (old, new))| new.start < old.start || new.end() > old.end()) {
        let overlaps_new_material = before.iter().zip(after).enumerate().any(|(other, (old_neighbor, new_neighbor))| {
            other != index
                && new
                    .range()
                    .intersect(&new_neighbor.range())
                    .is_some_and(|overlap| overlap.start < old.start.max(old_neighbor.start) || overlap.end > old.end().min(old_neighbor.end()))
        });
        if overlaps_new_material {
            return Err(bad(COMMAND, format!("move neighboring clips to restore the timing of `{}`", new.name)));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use soundcraft_model::{BitDepthSetting, ChannelFormat, TrackKind};

    fn fixture() -> (Engine, [(TrackId, Clip); 2]) {
        let mut s = Session { bit_depth: BitDepthSetting::Float32, ..Default::default() };
        // Generated stereo tones with a quiet lead-in and unequal channel levels.
        let left = (0..12_000).map(|frame| if frame < 756 { 0.0 } else { (frame as f32 * 0.15).sin() * 0.3 }).collect::<Vec<_>>();
        let right = left.iter().map(|sample| -sample * 0.5).collect();
        let pcm = craft_audio::AudioBuffer { sample_rate: s.sample_rate.hz(), channels: vec![left, right] };
        let source = io::add_source(&mut s, "Generated stereo tones", pcm, None, FileFormat::Wav);
        let tracks = ["polyphonic", "varispeed"].map(|name| {
            let track = s.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some(name));
            let mut clip = Clip::audio(s.new_clip_id(), name, source, 256, 1024, 8192);
            clip.gain_db = -3.0;
            clip.fade_in.len = 500;
            clip.fade_out.len = 400;
            crate::edit::place_clip(&mut s, track, clip.clone());
            (track, clip)
        });
        (Engine::new(s), tracks)
    }

    fn audio(e: &Engine, track: TrackId, clip: &Clip) -> Vec<Vec<f32>> {
        soundcraft_mix::render_clips(e.session(), track, clip.range())
    }

    fn conform(e: &mut Engine, track: TrackId, clip: &Clip, mode: &str) {
        e.execute(COMMAND, &json!({"track": track, "algorithm": mode})).unwrap();
        e.execute("clip.conform_to_tempo", &json!({"clip": clip.id, "source_bpm": 90.0})).unwrap();
    }

    #[test]
    fn disable_keep_and_revert_preserve_the_selected_audio_through_reopen() {
        for choice in ["keep", "revert"] {
            let (mut engine, tracks) = fixture();
            let dry = tracks.each_ref().map(|(track, original)| audio(&engine, *track, original));
            for ((track, original), mode) in tracks.iter().zip(["polyphonic", "varispeed"]) {
                conform(&mut engine, *track, original, mode);
            }
            let warped = tracks.each_ref().map(|(track, original)| {
                let clip = engine.session().find_clip(original.id).unwrap().1.clone();
                assert!(clip.length < original.length);
                assert_eq!(clip.start, original.start);
                let heard = audio(&engine, *track, &clip);
                assert!(heard.iter().flatten().any(|value| value.abs() > 0.1));
                (clip, heard)
            });

            let ids = tracks.each_ref().map(|(track, _)| *track);
            let disable = json!({"tracks": ids, "algorithm": "none", "on_disable": choice});
            let before = engine.session().clone();
            engine.execute(COMMAND, &disable).unwrap();
            assert!(engine.undo());
            assert!(engine.session() == &before);
            engine.execute(COMMAND, &disable).unwrap();

            let verify = |e: &Engine| {
                for (i, (track, original)) in tracks.iter().enumerate() {
                    let s = e.session();
                    let active = s.track(*track).unwrap();
                    assert_eq!(active.elastic, None);
                    assert!(!crate::edit::track_needs_elastic_resolution(s, active));
                    let clip = s.find_clip(original.id).unwrap().1;
                    assert_eq!(clip.stretch, 1.0);
                    assert_eq!(clip.start, original.start);
                    assert_eq!(clip.gain_db, original.gain_db);
                    assert_eq!((clip.fade_in, clip.fade_out), (original.fade_in, original.fade_out));
                    let (length, expected) = if choice == "keep" {
                        assert_ne!(clip.source(), original.source());
                        assert_eq!(declared_clip_tempo(s, clip.id), Some(120.0));
                        (warped[i].0.length, &warped[i].1)
                    } else {
                        assert_eq!(clip.content, original.content);
                        assert_eq!(declared_clip_tempo(s, clip.id), Some(90.0));
                        (original.length, &dry[i])
                    };
                    assert_eq!(clip.length, length);
                    assert_eq!(audio(e, *track, clip), *expected);
                }
            };
            verify(&engine);
            let directory = std::env::temp_dir().join(format!("sc-elastic-disable-{choice}-{}", std::process::id()));
            std::fs::create_dir_all(&directory).unwrap();
            let path = directory.join("timing.scraft");
            engine.execute("session.save_as", &json!({"path": path})).unwrap();
            let mut reopened = Engine::default();
            reopened.execute("session.open", &json!({"path": path})).unwrap();
            verify(&reopened);
            std::fs::remove_dir_all(directory).unwrap();
        }
    }

    #[test]
    fn revert_collision_keeps_every_target_track_and_clip_unchanged() {
        let (mut engine, [(pitch, first), (varispeed, second)]) = fixture();
        conform(&mut engine, pitch, &first, "polyphonic");
        conform(&mut engine, varispeed, &second, "varispeed");
        let edge = engine.session().find_clip(second.id).unwrap().1.end();
        let s = engine.session_mut();
        let following = Clip::audio(s.new_clip_id(), "Following", second.source().unwrap(), 0, edge, 2048);
        crate::edit::place_clip(s, varispeed, following);
        let before = engine.session().clone();

        let error = engine.execute(COMMAND, &json!({"tracks": [pitch, varispeed], "algorithm": "none", "on_disable": "revert"})).unwrap_err();
        assert!(error.to_string().contains("move neighboring clips"));
        assert!(engine.session() == &before);
    }
}
