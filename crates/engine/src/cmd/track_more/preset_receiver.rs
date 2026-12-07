use super::recall_preset;
use crate::cmd::{bad, str_param, track, track_param};
use crate::{Engine, Result};
use serde_json::{Value, json};
use soundcraft_model::{Route, TrackKind};

pub(super) fn create(e: &mut Engine, p: &Value) -> Result<Value> {
    const CMD: &str = "track.preset_receiver";
    let path = str_param(p, "path").filter(|path| !path.trim().is_empty()).ok_or_else(|| bad(CMD, "`path` required"))?;
    let source =
        track_param(e, CMD, p, "track")?.or_else(|| e.target_tracks().first().copied()).ok_or_else(|| bad(CMD, "select the source track"))?;
    let s = e.session();
    let index = s.track_index(source).ok_or_else(|| bad(CMD, "source track missing"))?;
    let tr = &s.tracks[index];
    if !tr.kind.is_audio_path() || tr.kind == TrackKind::Master {
        return Err(bad(CMD, "select a source track with an adjustable audio output"));
    }
    let position = s.tracks.iter().skip(index + 1).take_while(|t| track::in_folder(s, t.id, source)).count() + index + 1;
    let previous_output = tr.mixer.output.clone();
    let parent = tr.folder;

    let imported = recall_preset(e, CMD, p, path, Some(position), 0, false)?;
    let &[receiver] = imported.as_slice() else { return Err(bad(CMD, "select a single Aux track preset")) };
    let s = e.session_mut();
    let aux = s.track(receiver).filter(|t| t.kind == TrackKind::Aux).ok_or_else(|| bad(CMD, "the preset must describe an Aux track"))?;
    let format = aux.format;
    if format.channels() > soundcraft_mix::MAX_CHANNELS {
        return Err(bad(CMD, format!("the mixer supports up to {} channels per path", soundcraft_mix::MAX_CHANNELS)));
    }
    let bus_name = track::unique_folder_bus_name(s, &format!("{} Bus", aux.name), None);
    let bus = s.add_bus(&bus_name, format);
    if let Some(track) = s.track_mut(source) {
        track.mixer.output = Route::Bus(bus);
    }
    if let Some(aux) = s.track_mut(receiver) {
        aux.folder = parent;
        aux.mixer.input = Route::Bus(bus);
        aux.mixer.output = previous_output;
    }
    s.edit.selected_tracks = imported;
    Ok(json!({"track": receiver, "bus": bus}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use soundcraft_model::{ChannelFormat, Insert};

    #[test]
    fn inserts_a_preset_aux_in_the_existing_output_path_with_one_undo() {
        let dir = std::env::temp_dir().join(format!("sc-preset-receiver-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("receiver.json");
        let mut preset = Engine::default();
        preset.execute("track.new", &json!({"kind": "aux", "name": "Processor", "format": "Stereo"})).unwrap();
        preset.session_mut().tracks[0].mixer.inserts[0] = Some(Insert::new("eq_7band"));
        preset.execute("track.save_preset", &json!({"path": path})).unwrap();

        let mut e = Engine::default();
        e.execute("track.new", &json!({"name": "Spoken Word"})).unwrap();
        e.execute("track.output", &json!({"track": "Spoken Word", "output": "Dialogue Bus"})).unwrap();
        let route = e.session().tracks[0].mixer.output.clone();
        let undo = e.undo_history().len();
        let r = e.execute("track.preset_receiver", &json!({"track": "Spoken Word", "path": path})).unwrap();
        let s = e.session();
        let aux = s.track(serde_json::from_value(r["track"].clone()).unwrap()).unwrap();
        let bus = serde_json::from_value(r["bus"].clone()).unwrap();
        assert_eq!(aux.kind, TrackKind::Aux);
        assert_eq!(s.bus(bus).unwrap().format, ChannelFormat::Stereo);
        assert_eq!(s.tracks[0].mixer.output, Route::Bus(bus));
        assert_eq!(aux.mixer.input, Route::Bus(bus));
        assert_eq!(aux.mixer.output, route);
        assert_eq!(aux.mixer.inserts[0].as_ref().unwrap().plugin, "eq_7band");
        assert_eq!(e.undo_history().len(), undo + 1);
        assert!(e.undo());
        assert_eq!(e.session().tracks.len(), 1);
        assert_eq!(e.session().busses.len(), 1);
        assert_eq!(e.session().tracks[0].mixer.output, route);

        preset.execute("track.new", &json!({"name": "Audio Template"})).unwrap();
        preset.execute("track.save_preset", &json!({"path": path})).unwrap();
        assert!(e.execute("track.preset_receiver", &json!({"track": "Spoken Word", "path": path})).is_err());
        assert_eq!(e.session().tracks.len(), 1);
        assert_eq!(e.session().tracks[0].mixer.output, route);
        assert_eq!(e.undo_history().len(), undo);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
