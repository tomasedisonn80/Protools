use super::{Engine, Result, Value, bad, json, str_param, tracks_required};
use soundcraft_dsp::ParamInfo;
use soundcraft_model::{Session, TrackId};

const PREFIX: &str = "instrument.midi_learn.";

#[derive(Clone, Copy)]
pub struct InstrumentMidiBinding<'a> {
    pub track: TrackId,
    pub parameter: &'static ParamInfo,
    pub port: &'a str,
    pub channel: u8,
    pub cc: u8,
}

fn key(track: TrackId, plugin: &str, param: &str) -> String {
    format!("{PREFIX}{}:{plugin}:{param}", track.0)
}

fn saved(session: &Session) -> impl Iterator<Item = &str> {
    session.edit.flags.range(PREFIX.to_owned()..).map_while(|entry| entry.strip_prefix(PREFIX))
}

pub fn has_instrument_midi_bindings(session: &Session) -> bool {
    saved(session).next().is_some()
}

pub fn instrument_midi_bindings(session: &Session) -> impl Iterator<Item = InstrumentMidiBinding<'_>> {
    saved(session).filter_map(|entry| decode(session, entry))
}

fn decode<'a>(session: &Session, entry: &'a str) -> Option<InstrumentMidiBinding<'a>> {
    let (target, source) = entry.split_once('=')?;
    let mut target = target.splitn(3, ':');
    let track = TrackId(target.next()?.parse().ok()?);
    let plugin = target.next()?;
    let parameter = soundcraft_dsp::plugin_info(plugin)?.param(target.next()?)?;
    if session.track(track)?.instrument.as_ref()?.plugin != plugin {
        return None;
    }
    let mut source = source.splitn(3, ':');
    let channel = source.next()?.parse::<u8>().ok().filter(|channel| (1..=16).contains(channel))?;
    let cc = source.next()?.parse::<u8>().ok().filter(|cc| *cc < 120)?;
    let port = source.next().filter(|port| !port.is_empty())?;
    Some(InstrumentMidiBinding { track, parameter, port, channel, cc })
}

pub(super) fn configure(e: &mut Engine, params: &Value) -> Result<Value> {
    let command = "mix.instrument_midi_learn";
    let track = tracks_required(e, command, params)?.first().copied().ok_or_else(|| bad(command, "no track"))?;
    let plugin = e.session().track(track).and_then(|track| track.instrument.as_ref()).ok_or_else(|| bad(command, "the track has no instrument"))?;
    let param = str_param(params, "param")
        .and_then(|param| soundcraft_dsp::plugin_info(&plugin.plugin)?.param(param))
        .ok_or_else(|| bad(command, "choose a built-in instrument parameter"))?;
    let key = key(track, &plugin.plugin, param.id);
    if let Some(source) = params.get("source") {
        let value = if source.is_null() {
            None
        } else {
            let port = str_param(source, "port").filter(|port| !port.is_empty()).ok_or_else(|| bad(command, "choose an input port"))?;
            let channel = source
                .get("channel")
                .and_then(Value::as_u64)
                .filter(|channel| (1..=16).contains(channel))
                .ok_or_else(|| bad(command, "choose a MIDI channel from 1 to 16"))?;
            let cc = source
                .get("cc")
                .and_then(Value::as_u64)
                .filter(|cc| *cc < 120)
                .ok_or_else(|| bad(command, "choose a controller number from 0 to 119"))?;
            Some(format!("{key}={channel}:{cc}:{port}"))
        };
        let prefix = format!("{key}=");
        let flags = &mut e.session_mut().edit.flags;
        flags.retain(|entry| !entry.starts_with(&prefix));
        flags.extend(value);
    }
    let binding = instrument_midi_bindings(e.session()).find(|binding| binding.track == track && binding.parameter.id == param.id);
    Ok(json!({"track": track, "param": param.id, "source": binding.map(|b| json!({"port": b.port, "channel": b.channel, "cc": b.cc}))}))
}
