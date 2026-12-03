use crate::cmd::{bad, str_param, tracks_required};
use crate::{Engine, EngineError, Result, no_input};
use serde_json::{Value, json};
use soundcraft_mix::{MAX_CHANNELS, create_instance, is_third_party, main_channels, track_processing_width};
use soundcraft_model::{ChannelFormat, ClipContent, Insert, Mixer, Route, Session, Track, TrackKind};

const CMD: &str = "track.change_width";
type ProbeResult = std::result::Result<(), &'static str>;

pub(super) fn change_width(e: &mut Engine, p: &Value) -> Result<Value> {
    let rate = e.session().sample_rate.hz() as f32;
    change_width_using(e, p, |insert, channels| {
        // A disposable processor verifies the new width with the saved state. The session's
        // running processors are replaced only after all tracks pass this validation.
        let state = insert.state_bytes();
        let instance = create_instance(&insert.plugin, state.as_deref(), rate, 512, channels).ok_or("the plug-in could not be loaded")?;
        if instance.refused_state {
            return Err("the plug-in refused its saved state");
        }
        instance.plugin.prepared_for_channel_width(channels).then_some(()).ok_or("the host could not activate compatible audio ports")
    })
}

fn change_width_using(e: &mut Engine, p: &Value, probe: impl Fn(&Insert, usize) -> ProbeResult) -> Result<Value> {
    let tracks = tracks_required(e, CMD, p)?;
    let format = str_param(p, "format").and_then(ChannelFormat::from_id).ok_or_else(|| bad(CMD, "a valid `format` is required"))?;
    let s = e.session();
    let mut changes = Vec::new();
    for id in tracks {
        let Some(track) = s.track(id).filter(|track| track.format != format) else { continue };
        let input = validate_change(s, track, format, &probe)?;
        changes.push((id, input));
    }
    if !changes.is_empty() {
        let s = e.session_mut();
        let default_pan = Mixer::new(format).pan;
        for (id, input) in changes {
            let Some(track) = s.track_mut(id) else { continue };
            track.format = format;
            if let Some(input) = input {
                track.mixer.input = input;
            }
            let mut pan = default_pan.clone();
            for (target, original) in pan.iter_mut().zip(&track.mixer.pan) {
                *target = *original;
            }
            track.mixer.pan = pan;
        }
    }
    Ok(json!({"format": format}))
}

fn conflict(track: &Track, reason: impl std::fmt::Display) -> EngineError {
    bad(CMD, format!("{}: {reason}", track.name))
}

fn validate_change(s: &Session, track: &Track, format: ChannelFormat, probe: &impl Fn(&Insert, usize) -> ProbeResult) -> Result<Option<Route>> {
    if !track.kind.is_audio_path() {
        return Err(conflict(track, "this track has no adjustable audio channel width"));
    }
    let channels = format.channels();
    if channels > MAX_CHANNELS {
        return Err(conflict(track, format!("the mixer supports up to {MAX_CHANNELS} channels per strip")));
    }
    if track.kind == TrackKind::Master && format != s.main_format() {
        return Err(conflict(track, "the master width must match the main output format"));
    }
    validate_clips(s, track, format)?;
    let input = validate_routes(s, track, format)?;
    validate_plugins(s, track, format, probe)?;
    Ok(input)
}

fn validate_clips(s: &Session, track: &Track, format: ChannelFormat) -> Result<()> {
    for clip in track.playlists.iter().flat_map(|playlist| &playlist.clips).filter(|clip| clip.length > 0) {
        let ClipContent::Audio { source, .. } = &clip.content else { continue };
        let width = s.pool.get(*source).map(|data| data.buffer.channels.len()).or_else(|| s.source(*source).map(|meta| usize::from(meta.channels)));
        let width = width.filter(|width| *width > 0).ok_or_else(|| conflict(track, format!("cannot verify the width of clip ‘{}’", clip.name)))?;
        if width > format.channels() {
            return Err(conflict(track, format!("clip ‘{}’ has {width} channels and would lose audio at {}", clip.name, format.label())));
        }
        if width > 2 && track.channels() == format.channels() && track.format.speakers() != format.speakers() {
            return Err(conflict(track, format!("clip ‘{}’ uses the {} speaker layout", clip.name, track.format.label())));
        }
    }
    Ok(())
}

fn validate_routes(s: &Session, track: &Track, format: ChannelFormat) -> Result<Option<Route>> {
    let destinations = std::iter::once(&track.mixer.output).chain(track.mixer.sends.iter().flatten().map(|send| &send.target));
    for route in destinations {
        match route {
            Route::Hardware(name) => {
                let output =
                    s.outputs.iter().find(|output| output.name == *name).ok_or_else(|| conflict(track, format!("output ‘{name}’ is missing")))?;
                if output.format.channels() > MAX_CHANNELS {
                    return Err(conflict(track, format!("output ‘{name}’ exceeds the mixer channel limit")));
                }
            }
            _ => validate_bus(s, track, route)?,
        }
    }
    validate_bus(s, track, &track.mixer.input)?;
    if track.kind != TrackKind::Audio {
        return Ok(None);
    }
    if track.mixer.input == no_input::first_input(track.format) {
        return Ok(Some(no_input::first_input(format)));
    }
    if let Route::Hardware(name) = &track.mixer.input
        && hardware_input_width(name) != Some(format.channels())
    {
        return Err(conflict(track, format!("input ‘{name}’ does not provide a {}-channel path", format.channels())));
    }
    Ok(None)
}

fn validate_bus(s: &Session, track: &Track, route: &Route) -> Result<()> {
    if let Route::Bus(id) = *route {
        let bus = s.bus(id).ok_or_else(|| conflict(track, format!("routing refers to missing bus {}", id.0)))?;
        if bus.format.channels() > MAX_CHANNELS {
            return Err(conflict(track, format!("bus ‘{}’ exceeds the mixer channel limit", bus.name)));
        }
    }
    Ok(())
}

fn hardware_input_width(name: &str) -> Option<usize> {
    let channels = name.trim().strip_prefix("In ")?;
    let (first, last) = channels.split_once('-').unwrap_or((channels, channels));
    let first = first.trim().parse::<usize>().ok().filter(|first| *first > 0)?;
    last.trim().parse::<usize>().ok()?.checked_sub(first)?.checked_add(1)
}

fn validate_plugins(s: &Session, track: &Track, format: ChannelFormat, probe: &impl Fn(&Insert, usize) -> ProbeResult) -> Result<()> {
    let main = main_channels(s);
    let old = track_processing_width(track.kind, track.format, main);
    let new = track_processing_width(track.kind, format, main);
    if old == new {
        return Ok(());
    }
    for (index, insert) in track.mixer.inserts.iter().enumerate().filter_map(|(i, slot)| slot.as_ref().map(|insert| (i, insert))) {
        if is_third_party(&insert.plugin)
            && let Err(reason) = probe(insert, new)
        {
            let slot = (b'A' + index.min(25) as u8) as char;
            return Err(conflict(track, format!("insert {slot} ‘{}’ cannot use {new} channels ({reason})", insert.plugin)));
        }
    }
    if let Some(instrument) = &track.instrument
        && old.max(2) != new.max(2)
        && is_third_party(&instrument.plugin)
        && let Err(reason) = probe(instrument, new.max(2))
    {
        return Err(conflict(track, format!("instrument ‘{}’ cannot use {} channels ({reason})", instrument.plugin, new.max(2))));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use soundcraft_model::{Clip, FileFormat, SendSlot};

    #[test]
    fn checks_alternate_playlist_audio_and_hosted_insert_before_changing_any_track() {
        let mut e = Engine::default();
        e.execute("track.new", &json!({"name": "Empty"})).unwrap();
        e.execute("track.new", &json!({"name": "Room", "format": "Stereo"})).unwrap();
        let s = e.session_mut();
        let room = s.track_by_name("Room").unwrap().id;
        let stereo = craft_audio::AudioBuffer { sample_rate: s.sample_rate.hz(), channels: vec![vec![0.0; 32]; 2] };
        let source = crate::io::add_source(s, "Room.wav", stereo, None, FileFormat::Wav);
        let clip = Clip::audio(s.new_clip_id(), "Room take", source, 0, 0, 32);
        let track = s.track_mut(room).unwrap();
        track.playlist_mut().unwrap().clips.push(clip);
        track.mixer.inserts[0] = Some(Insert::new("clap:synthetic-stereo-only"));
        e.execute("track.playlist_new", &json!({"track": room, "name": "Blank take"})).unwrap();
        assert!(e.session().track(room).unwrap().clips().is_empty());

        let original = e.session().tracks.clone();
        let undo = e.undo_history().len();
        let error = e.execute(CMD, &json!({"tracks": ["Empty", "Room"], "format": "Mono"})).unwrap_err().to_string();
        assert!(error.contains("Room take"));
        assert_eq!(e.session().tracks, original);
        assert_eq!(e.undo_history().len(), undo);

        let error = change_width_using(&mut e, &json!({"tracks": ["Empty", "Room"], "format": "Quad"}), |insert, channels| {
            assert_eq!(insert.plugin, "clap:synthetic-stereo-only");
            assert_eq!(channels, 4);
            Err("the plug-in only exposes stereo ports")
        })
        .unwrap_err()
        .to_string();
        assert!(error.contains("insert A") && error.contains("4 channels"));
        assert_eq!(e.session().tracks, original);
        assert_eq!(e.undo_history().len(), undo);
    }

    #[test]
    fn resizing_preserves_compatible_plugins_routes_and_send_settings() {
        let mut e = Engine::default();
        e.execute("track.new", &json!({"name": "Source"})).unwrap();
        let s = e.session_mut();
        let source = s.track_by_name("Source").unwrap().id;
        let bus = s.add_bus("Print", ChannelFormat::Stereo);
        let track = s.track_mut(source).unwrap();
        track.mixer.output = Route::Bus(bus);
        track.mixer.sends[0] = Some(SendSlot { level_db: -7.0, pre_fader: true, ..SendSlot::new(Route::Bus(bus)) });
        track.mixer.inserts[0] = Some(Insert::new("eq_7band"));
        track.mixer.pan[0] = 0.5;
        let original = track.clone();

        e.execute(CMD, &json!({"track": source, "format": "Stereo"})).unwrap();
        let track = e.session().track(source).unwrap();
        assert_eq!(track.format, ChannelFormat::Stereo);
        assert_eq!(track.mixer.input, Route::Hardware("In 1-2".into()));
        assert_eq!(track.mixer.output, original.mixer.output);
        assert_eq!(track.mixer.sends, original.mixer.sends);
        assert_eq!(track.mixer.inserts, original.mixer.inserts);
        assert_eq!(track.mixer.pan[0], original.mixer.pan[0]);
        assert!(e.undo());
        assert_eq!(e.session().track(source), Some(&original));

        e.execute("track.input", &json!({"track": source, "input": "In 3"})).unwrap();
        let error = e.execute(CMD, &json!({"track": source, "format": "Stereo"})).unwrap_err().to_string();
        assert!(error.contains("In 3"));
        assert_eq!(e.session().track(source).unwrap().format, original.format);
    }
}
