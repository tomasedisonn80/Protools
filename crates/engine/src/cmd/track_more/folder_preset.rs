//! Portable folder templates. Identifiers in the file are local to that template.

use super::PRESET_FORMAT;
use super::recall::{PresetRecall, sanitize_automation};
use crate::cmd::{bad, track};
use crate::{Engine, EngineError, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use soundcraft_model::{AutomationLane, Bus, BusId, ChannelFormat, Insert, Mixer, Route, Session, Track, TrackId, TrackKind};
use std::collections::{HashMap, HashSet};

pub(super) const VERSION: u64 = 2;

#[derive(Serialize, Deserialize)]
struct FolderPreset {
    tracks: Vec<PresetTrack>,
    busses: Vec<Bus>,
}

#[derive(Serialize, Deserialize)]
struct PresetTrack {
    id: TrackId,
    folder: Option<TrackId>,
    name: String,
    kind: TrackKind,
    width: ChannelFormat,
    color: [u8; 3],
    mixer: Mixer,
    instrument: Option<Insert>,
    elastic: Option<String>,
    comments: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    automation: Option<Vec<AutomationLane>>,
    ticks_timebase: bool,
    folder_open: bool,
}

impl PresetTrack {
    fn capture(track: &Track, root: TrackId, recall: Option<PresetRecall>) -> Self {
        Self {
            id: track.id,
            folder: if track.id == root { None } else { track.folder },
            name: track.name.clone(),
            kind: track.kind,
            width: track.format,
            color: track.color,
            mixer: track.mixer.clone(),
            instrument: track.instrument.clone(),
            elastic: track.elastic.clone(),
            comments: track.comments.clone(),
            automation: recall.map(|_| track.automation.clone()),
            ticks_timebase: track.ticks_timebase,
            folder_open: track.folder_open,
        }
    }

    fn restore(
        mut self,
        id: TrackId,
        name: String,
        tracks: &HashMap<TrackId, TrackId>,
        busses: &HashMap<BusId, BusId>,
        recall: PresetRecall,
    ) -> Track {
        let mut track = Track::new(id, name, self.kind, self.width, self.color);
        track.folder = self.folder.and_then(|old| tracks.get(&old)).copied();
        track.folder_open = self.folder_open;
        track.ticks_timebase = self.ticks_timebase;
        if recall.instrument {
            track.instrument = self.instrument;
        }
        track.elastic = self.elastic;
        self.mixer.sanitize();
        let mixer = &mut self.mixer;
        mixer.vca = mixer.vca.and_then(|old| tracks.get(&TrackId(old))).map(|id| id.0);
        for route in [&mut mixer.input, &mut mixer.output].into_iter().chain(mixer.sends.iter_mut().flatten().map(|send| &mut send.target)) {
            if let Route::Bus(old) = route
                && let Some(new) = busses.get(old)
            {
                *old = *new;
            }
        }
        track.mixer.input = self.mixer.input.clone();
        track.mixer.output = self.mixer.output.clone();
        track.mixer.vca = self.mixer.vca;
        if recall.mixer {
            track.mixer.pan.clone_from(&self.mixer.pan);
        }
        sanitize_automation(self.automation.as_deref_mut());
        recall.apply(&mut track, &self.mixer, self.automation.as_deref(), Some(&self.comments));
        track
    }
}

fn mixer_busses(mixer: &Mixer) -> impl Iterator<Item = BusId> + '_ {
    [&mixer.input, &mixer.output].into_iter().chain(mixer.sends.iter().flatten().map(|send| &send.target)).filter_map(|route| match route {
        Route::Bus(bus) => Some(*bus),
        _ => None,
    })
}

pub(super) fn capture_with_choices(s: &Session, root: &Track, include_members: bool, recall: Option<PresetRecall>) -> Result<Value> {
    let members = s.tracks.iter().filter(|member| include_members && member.id != root.id && track::in_folder(s, member.id, root.id));
    let tracks: Vec<_> = std::iter::once(root).chain(members).map(|track| PresetTrack::capture(track, root.id, recall)).collect();
    let used: HashSet<_> = tracks.iter().flat_map(|track| mixer_busses(&track.mixer)).collect();
    let busses: Vec<_> = s.busses.iter().filter(|bus| used.contains(&bus.id)).collect();
    if busses.len() != used.len() {
        return Err(bad("track.save_preset", "folder routing refers to a missing bus"));
    }
    Ok(json!({"format": PRESET_FORMAT, "version": VERSION, "tracks": tracks, "busses": busses}))
}

fn invalid(reason: &str) -> EngineError {
    bad("track.load_preset", reason)
}

fn validate(preset: &FolderPreset) -> Result<()> {
    let root = preset.tracks.first().filter(|root| root.kind == TrackKind::Folder && root.folder.is_none());
    let root = root.ok_or_else(|| invalid("the folder preset must start with a root folder"))?;
    let tracks: HashMap<_, _> = preset.tracks.iter().map(|track| (track.id, track)).collect();
    let busses: HashSet<_> = preset.busses.iter().map(|bus| bus.id).collect();
    if tracks.len() != preset.tracks.len() || busses.len() != preset.busses.len() {
        return Err(invalid("the folder preset contains duplicate track or bus identifiers"));
    }
    for track in &preset.tracks {
        if track.id != root.id && !belongs_to_root(track, &tracks, root.id) {
            return Err(invalid("a folder preset member has an invalid parent chain"));
        }
        if mixer_busses(&track.mixer).any(|bus| !busses.contains(&bus)) {
            return Err(invalid("folder preset routing refers to a missing bus"));
        }
    }
    Ok(())
}

fn belongs_to_root(track: &PresetTrack, tracks: &HashMap<TrackId, &PresetTrack>, root: TrackId) -> bool {
    let mut current = track.folder;
    for _ in 0..64 {
        let Some(parent) = current.and_then(|id| tracks.get(&id)).filter(|parent| parent.kind == TrackKind::Folder) else { return false };
        if parent.id == root {
            return true;
        }
        current = parent.folder;
    }
    false
}

pub(super) fn restore_with_choices(e: &mut Engine, value: Value, recall: PresetRecall, position: Option<usize>) -> Result<Vec<TrackId>> {
    let preset: FolderPreset = serde_json::from_value(value).map_err(|err| invalid(&format!("invalid folder preset ({err})")))?;
    validate(&preset)?;
    let s = e.session_mut();
    let tracks: HashMap<_, _> = preset.tracks.iter().map(|track| (track.id, TrackId(s.alloc()))).collect();
    let busses = preset.busses.iter().map(|bus| (bus.id, s.add_bus(&track::unique_folder_bus_name(s, &bus.name, None), bus.format))).collect();
    let mut inserted = Vec::new();
    let position = position.unwrap_or_else(|| s.tracks.iter().position(|track| track.kind == TrackKind::Master).unwrap_or(s.tracks.len()));
    for (offset, track) in preset.tracks.into_iter().enumerate() {
        let id = tracks[&track.id];
        let name = s.unique_track_name(&track.name);
        s.tracks.insert(position + offset, track.restore(id, name, &tracks, &busses, recall));
        inserted.push(id);
    }
    s.edit.selected_tracks = inserted.clone();
    Ok(inserted)
}

#[cfg(test)]
mod tests {
    use super::*;
    use soundcraft_model::SendSlot;

    #[test]
    fn folder_preset_restores_nested_tracks_and_busses_with_one_undo() {
        let dir = std::env::temp_dir().join(format!("sc-folder-preset-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("folder.json");
        let mut original = crate::demo::demo_engine();
        for row in [json!({"name": "Band", "kind": "folder"}), json!({"name": "Drums", "kind": "folder"}), json!({"name": "Level", "kind": "vca"})] {
            original.execute("track.new", &row).unwrap();
        }
        for (tracks, folder) in [(vec!["Kick", "Snare"], "Drums"), (vec!["Drums", "Bass", "Level"], "Band")] {
            original.execute("track.move_to_folder", &json!({"tracks": tracks, "folder": folder})).unwrap();
        }
        original.execute("track.vca", &json!({"track": "Kick", "vca": "Level"})).unwrap();
        let s = original.session_mut();
        let root = s.track_by_name("Band").unwrap().id;
        let drums = s.track_by_name("Drums").unwrap();
        let Route::Bus(drums_bus) = drums.mixer.input else { panic!("routing folder has no input bus") };
        let collision_name = s.bus(drums_bus).unwrap().name.to_ascii_lowercase();
        let cue = s.add_bus("New Cue", ChannelFormat::Stereo);
        let kick = s.track_by_name("Kick").unwrap().id;
        let kick = s.track_mut(kick).unwrap();
        kick.mixer.inserts[0] = Some(Insert::new("compressor"));
        kick.mixer.sends[0] = Some(SendSlot { level_db: -9.0, ..SendSlot::new(Route::Bus(cue)) });
        let names: Vec<_> = s.tracks.iter().filter(|item| item.id == root || track::in_folder(s, item.id, root)).map(|t| t.name.clone()).collect();

        for include in [true, false] {
            original.execute("track.save_preset", &json!({"track": root, "path": path, "include_members": include})).unwrap();
            let mut destination = Engine::default();
            let collision = destination.session_mut().add_bus(&collision_name, ChannelFormat::Mono);
            let result = destination.execute("track.load_preset", &json!({"path": path})).unwrap();
            let s = destination.session();
            let loaded: Vec<_> = s.tracks.iter().map(|t| &t.name).collect();
            assert_eq!(loaded, if include { names.iter().collect::<Vec<_>>() } else { vec![&names[0]] });
            assert_eq!(result["tracks"], json!(s.tracks.iter().map(|track| track.id).collect::<Vec<_>>()));
            assert!(s.tracks.iter().all(|track| track.clips().is_empty()));
            let band = s.track_by_name("Band").unwrap();
            assert!(band.is_folder());
            if include {
                let drums = s.track_by_name("Drums").unwrap();
                let kick = s.track_by_name("Kick").unwrap();
                let level = s.track_by_name("Level").unwrap();
                assert_eq!(drums.folder, Some(band.id));
                assert_eq!(kick.folder, Some(drums.id));
                assert_eq!(drums.mixer.output, band.mixer.input);
                assert_eq!(kick.mixer.output, drums.mixer.input);
                assert_ne!(drums.mixer.input, Route::Bus(collision));
                assert_eq!(kick.mixer.vca, Some(level.id.0));
                assert_eq!(kick.mixer.inserts[0].as_ref().unwrap().plugin, "compressor");
                let send = kick.mixer.sends[0].as_ref().unwrap();
                assert_eq!(send.target, Route::Bus(s.bus_by_name("New Cue").unwrap().id));
                assert_eq!(send.level_db, -9.0);
            }
            assert_eq!(destination.undo_history().len(), 1);
            assert!(destination.undo());
            assert!(destination.session().tracks.is_empty());
            assert_eq!(destination.session().busses.len(), 1);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn invalid_parent_chains_fail_before_allocating_any_tracks() {
        let mut e = Engine::default();
        e.execute("track.new", &json!({"name": "Root", "kind": "folder"})).unwrap();
        e.execute("track.new", &json!({"name": "Nested", "kind": "folder"})).unwrap();
        e.execute("track.move_to_folder", &json!({"track": "Nested", "folder": "Root"})).unwrap();
        let s = e.session();
        let mut preset = capture_with_choices(s, s.track_by_name("Root").unwrap(), true, None).unwrap();
        preset["tracks"][1]["folder"] = preset["tracks"][1]["id"].clone();
        let old = e.session_arc();
        assert!(restore_with_choices(&mut e, preset, PresetRecall::FOLDER, None).is_err());
        assert!(std::sync::Arc::ptr_eq(&e.session_arc(), &old));
    }
}
