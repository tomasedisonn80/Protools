//! Microphone preamp bindings: name input paths on supported hardware and send linked gain
//! changes without touching the track's digital trim.
use super::{CommandSpec, bad, str_param, track_param};
use crate::cmd::always;
use crate::{Engine, Result, cmd};
use serde_json::{Value, json};
use soundcraft_model::preamp::{self, MOCK_CHANNELS, MOCK_DEVICE, PreampBinding};
use soundcraft_model::{Route, TrackId};

pub(super) fn specs() -> [CommandSpec; 2] {
    [
        cmd!(
            "setup.preamp_bindings",
            "Mic Preamp Bindings",
            ["Setup"],
            None,
            "{action?: list|bind|remove, input?, device?: Mock Preamp, channel?: 1..8, gain_db?: -20..60} — link a named input path to a preamp channel",
            always,
            bindings
        ),
        cmd!(
            "mix.preamp_gain",
            "Preamp Gain",
            ["Mix"],
            None,
            "{track?, db?: -20..60} — read or move the linked preamp gain while keeping the digital trim",
            always,
            gain
        ),
    ]
}

fn report(e: &Engine, binding: &PreampBinding) -> Value {
    json!({
        "input": binding.input,
        "device": binding.device,
        "channel": binding.channel,
        "gain_db": binding.gain_db,
        "hardware_gain_db": e.preamp_hardware_gain(&binding.device, binding.channel),
    })
}

fn bindings(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "setup.preamp_bindings";
    match str_param(p, "action").unwrap_or("list") {
        "list" => Ok(json!({
            "device": {"name": MOCK_DEVICE, "channels": MOCK_CHANNELS},
            "bindings": preamp::bindings(&e.session().edit).iter().map(|binding| report(e, binding)).collect::<Vec<_>>(),
        })),
        "bind" => {
            let name =
                p.get("input").and_then(Value::as_str).map(str::trim).filter(|name| !name.is_empty()).ok_or_else(|| bad(ID, "`input` required"))?;
            let path = soundcraft_model::io_paths::input_paths(&e.session().edit)
                .into_iter()
                .find(|path| path.name.eq_ignore_ascii_case(name))
                .ok_or_else(|| bad(ID, format!("no input path `{name}`")))?;
            let device = p.get("device").and_then(Value::as_str).unwrap_or(MOCK_DEVICE);
            if device != MOCK_DEVICE {
                return Err(bad(ID, format!("the fixtures support only `{MOCK_DEVICE}`")));
            }
            let channel = p
                .get("channel")
                .and_then(Value::as_u64)
                .and_then(|channel| u16::try_from(channel).ok())
                .filter(|channel| (1..=MOCK_CHANNELS).contains(channel))
                .ok_or_else(|| bad(ID, "`channel` must be 1 through 8"))?;
            if preamp::binding_for_channel(&e.session().edit, MOCK_DEVICE, channel).is_some_and(|other| !other.input.eq_ignore_ascii_case(&path.name))
            {
                return Err(bad(ID, format!("preamp channel {channel} is already assigned")));
            }
            let previous = preamp::binding_for_input(&e.session().edit, &path.name);
            let gain_db = match p.get("gain_db") {
                Some(value) => value
                    .as_f64()
                    .map(|gain| gain as f32)
                    .filter(|gain| preamp::GAIN_RANGE.contains(gain))
                    .ok_or_else(|| bad(ID, "`gain_db` must be between -20 and 60"))?,
                None => preamp::binding_for_input(&e.session().edit, &path.name).map_or(0.0, |binding| binding.gain_db),
            };
            let binding = PreampBinding { input: path.name.clone(), device: MOCK_DEVICE.to_owned(), channel, gain_db };
            if !preamp::set_binding(&mut e.session_mut().edit, &binding) {
                return Err(bad(ID, "that input path or preamp channel cannot be assigned"));
            }
            if let Some(previous) = previous.filter(|binding| binding.channel != channel) {
                e.clear_preamp_gain(&previous.device, previous.channel);
            }
            e.set_preamp_gain(MOCK_DEVICE, channel, gain_db);
            Ok(json!({"binding": report(e, &binding)}))
        }
        "remove" => {
            let name =
                p.get("input").and_then(Value::as_str).map(str::trim).filter(|name| !name.is_empty()).ok_or_else(|| bad(ID, "`input` required"))?;
            let removed = preamp::binding_for_input(&e.session().edit, name);
            if !preamp::remove_input(&mut e.session_mut().edit, name) {
                return Err(bad(ID, format!("no preamp is bound to `{name}`")));
            }
            if let Some(binding) = removed {
                e.clear_preamp_gain(&binding.device, binding.channel);
            }
            Ok(json!({"removed": name}))
        }
        action => Err(bad(ID, format!("unknown action `{action}`"))),
    }
}

fn gain(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "mix.preamp_gain";
    let track = match track_param(e, ID, p, "track")? {
        Some(track) => track,
        None => e.session().edit.selected_tracks.first().copied().ok_or_else(|| bad(ID, "select a track or pass `track`"))?,
    };
    let input = match e.session().track(track).map(|track| track.mixer.input.clone()) {
        Some(Route::Hardware(input)) => input,
        _ => return Err(bad(ID, "the track is not recording from a hardware input path")),
    };
    let mut binding = preamp::binding_for_input(&e.session().edit, &input).ok_or_else(|| bad(ID, format!("no preamp is bound to `{input}`")))?;
    if let Some(value) = p.get("db") {
        let db = value
            .as_f64()
            .map(|db| db as f32)
            .filter(|db| preamp::GAIN_RANGE.contains(db))
            .ok_or_else(|| bad(ID, "`db` must be between -20 and 60"))?;
        binding.gain_db = db;
        if !preamp::set_binding(&mut e.session_mut().edit, &binding) {
            return Err(bad(ID, "the preamp binding could not store the gain"));
        }
        e.set_preamp_gain(&binding.device, binding.channel, db);
    }
    let digital_trim_db = e.session().track(track).map(|track| track.mixer.trim_db).unwrap_or_default();
    Ok(json!({
        "track": track.0,
        "input": binding.input,
        "device": binding.device,
        "channel": binding.channel,
        "gain_db": binding.gain_db,
        "hardware_gain_db": e.preamp_hardware_gain(&binding.device, binding.channel),
        "digital_trim_db": digital_trim_db,
    }))
}

/// The track currently fed by a bound preamp, for the mixer strip's linked gain control.
pub fn linked_preamp(engine: &Engine, track: TrackId) -> Option<(PreampBinding, Option<f32>, f32)> {
    let track = engine.session().track(track)?;
    let Route::Hardware(input) = &track.mixer.input else { return None };
    let binding = preamp::binding_for_input(&engine.session().edit, input)?;
    Some((binding.clone(), engine.preamp_hardware_gain(&binding.device, binding.channel), track.mixer.trim_db))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session_with_mics() -> Engine {
        let mut e = Engine::default();
        for (channel, name) in [("Mic A", 0), ("Mic B", 1)] {
            e.execute("setup.io_inputs", &json!({"action":"create","name":channel,"format":"mono","first_channel":name})).unwrap();
        }
        e.execute("track.new", &json!({"rows":[{"name":"Host","format":"mono"},{"name":"Guest","format":"mono"}]})).unwrap();
        e.execute("track.input", &json!({"tracks":["Host"],"input":"Mic A","create_bus":false})).unwrap();
        e.execute("track.input", &json!({"tracks":["Guest"],"input":"Mic B","create_bus":false})).unwrap();
        e
    }

    #[test]
    fn two_mock_preamps_follow_renamed_input_paths_through_reopen() {
        let mut e = session_with_mics();
        for (input, channel, gain) in [("Mic A", 1, 12.0), ("Mic B", 2, 18.0)] {
            let report = e.execute("setup.preamp_bindings", &json!({"action":"bind","input":input,"channel":channel,"gain_db":gain})).unwrap();
            assert_eq!((report["binding"]["device"].as_str(), report["binding"]["channel"].as_u64()), (Some(MOCK_DEVICE), Some(channel)));
        }
        e.execute("setup.io_inputs", &json!({"action":"rename","name":"Mic A","new_name":"Host Mic"})).unwrap();
        let track = e.session().track_by_name("Host").unwrap().id;
        assert_eq!(e.session().track(track).unwrap().mixer.input, Route::Hardware("Host Mic".into()), "the track follows its renamed path");
        let report = e.execute("mix.preamp_gain", &json!({"track":track})).unwrap();
        assert_eq!((report["input"].as_str(), report["channel"].as_u64()), (Some("Host Mic"), Some(1)));

        let (bytes, _) = crate::io::session_bundle(e.session()).unwrap();
        let mut reopened = Engine::default();
        crate::io::open_session_bytes(&mut reopened, "Preamps.scraftz", &bytes).unwrap();
        let host = reopened.session().track_by_name("Host").unwrap().id;
        let guest = reopened.session().track_by_name("Guest").unwrap().id;
        let host_report = reopened.execute("mix.preamp_gain", &json!({"track":host})).unwrap();
        assert_eq!((host_report["device"].as_str(), host_report["channel"].as_u64()), (Some(MOCK_DEVICE), Some(1)));
        let guest_report = reopened.execute("mix.preamp_gain", &json!({"track":guest})).unwrap();
        assert_eq!((guest_report["device"].as_str(), guest_report["channel"].as_u64()), (Some(MOCK_DEVICE), Some(2)));
        assert_eq!(guest_report["hardware_gain_db"], 18.0, "reopening restores the gain stored with the binding");
        let constructed = Engine::new(reopened.session().clone());
        assert_eq!(constructed.preamp_hardware_gain(MOCK_DEVICE, 1), Some(12.0));
        assert_eq!(constructed.preamp_hardware_gain(MOCK_DEVICE, 2), Some(18.0), "the public constructor mirrors stored gains too");
        assert!(
            reopened.execute("setup.preamp_bindings", &json!({"action":"bind","input":"Mic A","channel":1})).is_err(),
            "a hardware channel cannot feed two paths"
        );
    }

    #[test]
    fn linked_gain_reaches_the_mock_preamp_and_leaves_digital_trim_alone() {
        let mut e = session_with_mics();
        e.execute("setup.preamp_bindings", &json!({"action":"bind","input":"Mic B","channel":3,"gain_db":9.0})).unwrap();
        let guest = e.session().track_by_name("Guest").unwrap().id;
        e.execute("mix.trim", &json!({"tracks":[guest],"db":-4.5})).unwrap();
        let report = e.execute("mix.preamp_gain", &json!({"track":guest,"db":23.5})).unwrap();
        assert_eq!((report["device"].as_str(), report["channel"].as_u64(), report["gain_db"].as_f64()), (Some(MOCK_DEVICE), Some(3), Some(23.5)));
        assert_eq!(e.preamp_hardware_gain(MOCK_DEVICE, 3), Some(23.5), "the mock device receives the command");
        assert_eq!(e.session().track(guest).unwrap().mixer.trim_db, -4.5, "digital trim stays separate");
        assert_eq!(report["digital_trim_db"], -4.5);
        assert!(e.undo());
        assert_eq!(e.preamp_hardware_gain(MOCK_DEVICE, 3), Some(9.0), "undo restores the gain last stored in the document");
        assert!(e.redo());
        assert_eq!(e.preamp_hardware_gain(MOCK_DEVICE, 3), Some(23.5));
        e.execute("setup.preamp_bindings", &json!({"action":"bind","input":"Mic B","channel":5,"gain_db":2.0})).unwrap();
        assert_eq!(e.preamp_hardware_gain(MOCK_DEVICE, 3), None, "moving the binding clears the old channel's hardware gain");
        assert_eq!(e.preamp_hardware_gain(MOCK_DEVICE, 5), Some(2.0));
        assert!(e.execute("mix.preamp_gain", &json!({"track":guest,"db":61.0})).is_err());
        assert!(e.execute("mix.preamp_gain", &json!({"track":"None","db":1.0})).is_err());
    }
}
