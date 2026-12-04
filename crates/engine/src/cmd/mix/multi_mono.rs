use super::{INSERT_SLOTS, track_slot};
use crate::{Engine, Result, cmd::bad};
use serde_json::{Value, json};
use soundcraft_model::{Insert, TrackId, multi_mono};

const MODE: &str = "mix.multi_mono";
const LINK: &str = "mix.multi_mono_link";
const PARAM: &str = "mix.multi_mono_parameter";

fn target<'a>(e: &'a Engine, id: &str, p: &Value) -> Result<(TrackId, usize, usize, &'a Insert)> {
    let (track, slot) = track_slot(e, p, id, INSERT_SLOTS)?;
    let session = e.session();
    let entry = session.track(track).ok_or_else(|| bad(id, "no track"))?;
    let width = soundcraft_mix::insert_processing_width(entry, soundcraft_mix::master_path_width(session, entry), slot);
    let insert = entry
        .mixer
        .inserts
        .get(slot)
        .and_then(Option::as_ref)
        .filter(|insert| multi_mono::supported(&insert.plugin) && entry.kind.is_audio_path())
        .ok_or_else(|| bad(id, "choose a built-in effect that supports independent mono processing"))?;
    Ok((track, slot, width, insert))
}

pub(super) fn set_mode(e: &mut Engine, p: &Value) -> Result<Value> {
    let (track, slot, width, _) = target(e, MODE, p)?;
    let old = multi_mono::enabled(&e.session().edit, track, slot);
    let enabled = p.get("value").map(|value| value.as_bool().ok_or_else(|| bad(MODE, "`value` must be a boolean"))).transpose()?.unwrap_or(old);
    if enabled && width < 2 {
        return Err(bad(MODE, "multi-mono requires a multichannel strip"));
    }
    if enabled != old {
        multi_mono::set_enabled(&mut e.session_mut().edit, track, slot, enabled);
    }
    Ok(json!({"track": track, "slot": slot, "channels": width, "value": enabled}))
}

pub(super) fn set_links(e: &mut Engine, p: &Value) -> Result<Value> {
    let (track, slot, width, _) = target(e, LINK, p)?;
    if !multi_mono::enabled(&e.session().edit, track, slot) || width < 2 {
        return Err(bad(LINK, "enable multi-mono for this insert"));
    }
    let old = multi_mono::linked_channels(&e.session().edit, track, slot, width);
    let Some(channels) = p.get("channels") else { return Ok(json!({"channels": old})) };
    let channels = channels.as_array().ok_or_else(|| bad(LINK, "`channels` must be an array"))?;
    let mut selected: Vec<_> = channels
        .iter()
        .map(|channel| channel.as_u64().and_then(|channel| usize::try_from(channel).ok()).filter(|channel| (1..=width).contains(channel)))
        .collect::<Option<_>>()
        .ok_or_else(|| bad(LINK, "choose channels on the strip"))?;
    selected.sort_unstable();
    selected.dedup();
    if selected != old {
        multi_mono::set_linked_channels(&mut e.session_mut().edit, track, slot, &selected);
    }
    Ok(json!({"channels": selected}))
}

pub(super) fn set_parameter(e: &mut Engine, p: &Value) -> Result<Value> {
    let (track, slot, width, insert) = target(e, PARAM, p)?;
    let channel = p
        .get("channel")
        .and_then(Value::as_u64)
        .and_then(|n| usize::try_from(n).ok())
        .filter(|n| (1..=width).contains(n))
        .ok_or_else(|| bad(PARAM, "choose a channel on the strip"))?;
    if !multi_mono::enabled(&e.session().edit, track, slot) || width < 2 {
        return Err(bad(PARAM, "enable multi-mono for this insert"));
    }
    let parameter = p
        .get("param")
        .and_then(Value::as_str)
        .and_then(|name| soundcraft_dsp::plugin_info(&insert.plugin)?.param(name))
        .ok_or_else(|| bad(PARAM, "choose a parameter on the insert"))?;
    let previous = multi_mono::parameter(&e.session().edit, track, slot, channel, parameter.id);
    let value = match p.get("value") {
        None => previous,
        Some(Value::Null) => None,
        Some(value) => {
            let value = value.as_f64().filter(|val| val.is_finite()).ok_or_else(|| bad(PARAM, "`value` must be a number or null"))?;
            Some(parameter.clamp(value.clamp(f64::from(parameter.min), f64::from(parameter.max)) as f32))
        }
    };
    let effective = value.unwrap_or_else(|| insert.params.get(parameter.id).copied().unwrap_or(parameter.default));
    if p.get("value").is_some() {
        let edit = &e.session().edit;
        let mut targets = multi_mono::linked_channels(edit, track, slot, width);
        if !targets.contains(&channel) {
            targets = vec![channel];
        }
        targets.retain(|&channel| multi_mono::parameter(edit, track, slot, channel, parameter.id) != value);
        if !targets.is_empty() {
            let edit = &mut e.session_mut().edit;
            for channel in targets {
                multi_mono::set_parameter(edit, track, slot, channel, parameter.id, value);
            }
        }
    }
    Ok(json!({"channel": channel, "param": parameter.id, "override": value, "value": effective}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{edit, io};
    use soundcraft_model::{ChannelFormat, Clip, FileFormat, Session, TrackKind};
    use soundcraft_time::Range;

    #[test]
    fn split_mono_gain_processes_stereo_channels_independently_and_survives_session_reopen() {
        let mut session = Session::default();
        let track = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Split source"));
        let range = Range::new(0, 16_000);
        let audio = craft_audio::AudioBuffer { sample_rate: session.sample_rate.hz(), channels: vec![vec![0.25; 16_000]; 2] };
        let source = io::add_source(&mut session, "Synthetic stereo source", audio, None, FileFormat::Wav);
        let clip = Clip::audio(session.new_clip_id(), "Generated PCM", source, 0, 0, range.len());
        edit::place_clip(&mut session, track, clip);
        let mut e = Engine::new(session);
        let render = |e: &Engine| soundcraft_mix::render_range(e.session(), range, 128);
        let dry = render(&e);
        e.execute("mix.insert", &json!({"track": track, "slot": "a", "plugin": "gain"})).unwrap();
        e.execute(MODE, &json!({"track": track, "slot": "a", "value": true})).unwrap();
        for (channel, value) in [(1, -6.0), (2, -18.0)] {
            e.execute(PARAM, &json!({"track": track, "slot": "a", "channel": channel, "param": "gain", "value": value})).unwrap();
        }
        let first = render(&e);
        let expected = |ch: usize, db| dry[ch][14_000] * soundcraft_dsp::db_to_gain(db);
        assert!((first[0][14_000] - expected(0, -6.0)).abs() < 1e-5);
        assert!((first[1][14_000] - expected(1, -18.0)).abs() < 1e-5);
        e.execute(PARAM, &json!({"track": track, "slot": "a", "channel": 1, "param": "gain", "value": -3.0})).unwrap();
        let adjusted = render(&e);
        assert!((adjusted[0][14_000] - expected(0, -3.0)).abs() < 1e-5);
        assert_eq!(adjusted[1], first[1]);

        let dir = std::env::temp_dir().join(format!("soundcraft-multi-mono-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Split.scraft");
        e.execute("session.save_as", &json!({"path": path})).unwrap();
        let mut restored = Engine::default();
        let result = restored.execute("session.open", &json!({"path": path})).unwrap();
        assert_eq!(result["missing"], json!([]));
        let reloaded = render(&restored);
        for (after, expected) in reloaded.iter().flatten().zip(adjusted.iter().flatten()) {
            assert!((after - expected).abs() < 2e-5);
        }
        assert_eq!(restored.execute(PARAM, &json!({"track": track, "slot": "a", "channel": 2, "param": "gain"})).unwrap()["override"], -18.0);
        restored.execute(PARAM, &json!({"track": track, "slot": "a", "channel": 2, "param": "gain", "value": null})).unwrap();
        let shared = render(&restored);
        assert!((shared[1][14_000] - dry[1][14_000]).abs() < 1e-5);
        assert_eq!(shared[0], reloaded[0]);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[cfg(test)]
mod linked_tests {
    use super::*;
    use crate::{edit, io};
    use soundcraft_model::{ChannelFormat, Clip, FileFormat, Session, TrackKind};
    use soundcraft_time::Range;

    #[test]
    fn linked_quad_channels_share_edits_and_undo_without_affecting_other_outputs() {
        let mut session = Session::default();
        let track = session.add_track(TrackKind::Audio, ChannelFormat::Quad, Some("Quad source"));
        let range = Range::new(0, 16_000);
        let sample_rate = session.sample_rate.hz();
        let channels = [0.08, 0.16, 0.24, 0.32].into_iter().map(|amplitude| vec![amplitude; 16_000]).collect();
        let source = io::add_source(&mut session, "Generated quad signal", craft_audio::AudioBuffer { sample_rate, channels }, None, FileFormat::Wav);
        let clip = Clip::audio(session.new_clip_id(), "Generated signal", source, 0, 0, range.len());
        edit::place_clip(&mut session, track, clip);
        let mut engine = Engine::new(session);
        let render = |engine: &Engine| soundcraft_mix::render_track_insert_prefix(engine.session(), track, range, 0).unwrap();
        let set = |engine: &mut Engine, channel, value| {
            engine.execute(PARAM, &json!({"track": track, "slot": 0, "channel": channel, "param": "gain", "value": value})).unwrap();
        };
        let link = |engine: &mut Engine, channels: &[usize]| {
            engine.execute(LINK, &json!({"track": track, "slot": 0, "channels": channels})).unwrap();
        };

        let dry = render(&engine);
        assert_eq!(dry.len(), 4);
        assert!(dry.iter().all(|channel| channel[14_000].abs() > 0.05));
        engine.execute("mix.insert", &json!({"track": track, "slot": 0, "plugin": "gain"})).unwrap();
        engine.execute(MODE, &json!({"track": track, "slot": 0, "value": true})).unwrap();
        for (channel, db) in [(1, -3.0), (2, -6.0), (3, -9.0), (4, -12.0)] {
            set(&mut engine, channel, db);
        }
        let independent = render(&engine);
        link(&mut engine, &[1, 3]);
        assert_eq!(render(&engine), independent);
        assert_eq!(engine.execute(LINK, &json!({"track": track, "slot": 0})).unwrap()["channels"], json!([1, 3]));

        let history = engine.undo_history();
        set(&mut engine, 1, -18.0);
        assert_eq!(engine.undo_history().len(), history.len() + 1);
        let linked = render(&engine);
        for channel in [0, 2] {
            assert!((linked[channel][14_000] / dry[channel][14_000] - soundcraft_dsp::db_to_gain(-18.0)).abs() < 0.001);
        }
        for channel in [1, 3] {
            assert_eq!(linked[channel], independent[channel]);
        }
        engine.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(render(&engine), independent);
        engine.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(render(&engine), linked);

        link(&mut engine, &[]);
        set(&mut engine, 1, -1.0);
        let unlinked = render(&engine);
        assert!(unlinked[0][14_000] > linked[0][14_000] * 5.0);
        assert_eq!(&unlinked[1..], &linked[1..]);
        engine.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(render(&engine), linked);
        engine.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(engine.execute(LINK, &json!({"track": track, "slot": 0})).unwrap()["channels"], json!([1, 3]));
        set(&mut engine, 3, -9.0);
        let relinked = render(&engine);
        assert!(relinked[0][14_000] > linked[0][14_000] * 2.0 && relinked[2][14_000] > linked[2][14_000] * 2.0);
    }
}
