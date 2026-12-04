use super::slot_of;
use crate::cmd::{bad, track_param, tracks_required};
use crate::{Engine, Result};
use serde_json::{Value, json};
use soundcraft_model::{
    AutoParam, AutomationLane, AutomationLaneAccess, BusId, INSERT_SLOTS, Insert, Session, TrackId, automation_lane_flag,
    plugin_automation_arm_prefix, plugin_aux, sidechain,
};

#[derive(Clone, Copy)]
struct Address {
    track: TrackId,
    slot: usize,
}

impl Address {
    fn matches(self, lane: &AutomationLane) -> bool {
        matches!(lane.param, AutoParam::Plugin { slot, .. } if usize::from(slot) == self.slot)
    }

    fn prefixes(self) -> [String; 3] {
        let param = AutoParam::Plugin { slot: self.slot as u8, param: String::new() };
        [
            plugin_automation_arm_prefix(self.track, self.slot),
            automation_lane_flag(AutomationLaneAccess::Read, self.track, &param),
            automation_lane_flag(AutomationLaneAccess::Write, self.track, &param),
        ]
    }
}

#[derive(Default)]
struct Contents {
    insert: Option<Insert>,
    mono_settings: soundcraft_model::multi_mono::Settings,
    lanes: Vec<AutomationLane>,
    flags: Vec<(usize, String)>,
    key: Option<BusId>,
    auxiliary: Vec<(u32, BusId)>,
}

impl Contents {
    fn read(session: &Session, address: Address) -> Option<Self> {
        let track = session.track(address.track)?;
        let insert = track.mixer.inserts.get(address.slot)?.clone();
        let lanes = track.automation.iter().filter(|lane| address.matches(lane)).cloned().collect();
        let mut flags = Vec::new();
        for (index, prefix) in address.prefixes().iter().enumerate() {
            flags.extend(session.edit.flags.iter().filter_map(|flag| flag.strip_prefix(prefix).map(|tail| (index, tail.to_owned()))));
        }
        let key = sidechain::insert_key(&session.edit, address.track, address.slot);
        let auxiliary = plugin_aux::routes(&session.edit)
            .filter(|route| {
                route.track == address.track
                    && route.slot == Some(address.slot)
                    && insert.as_ref().is_some_and(|insert| insert.plugin == route.plugin)
            })
            .map(|route| (route.port, route.bus))
            .collect();
        Some(Self {
            insert,
            lanes,
            flags,
            key,
            auxiliary,
            mono_settings: soundcraft_model::multi_mono::settings(&session.edit, address.track, address.slot),
        })
    }

    fn write(self, session: &mut Session, address: Address) {
        if let Some(track) = session.track_mut(address.track)
            && let Some(insert) = track.mixer.inserts.get_mut(address.slot)
        {
            let plugin = self.insert.as_ref().map(|insert| insert.plugin.clone());
            *insert = self.insert;
            track.automation.retain(|lane| !address.matches(lane));
            track.automation.extend(self.lanes.into_iter().map(|mut lane| {
                if let AutoParam::Plugin { slot, .. } = &mut lane.param {
                    *slot = address.slot as u8;
                }
                lane
            }));
            let prefixes = address.prefixes();
            session.edit.flags.retain(|flag| !prefixes.iter().any(|prefix| flag.starts_with(prefix)));
            session.edit.flags.extend(self.flags.into_iter().map(|(index, tail)| format!("{}{tail}", prefixes[index])));
            sidechain::set_insert_key(&mut session.edit, address.track, address.slot, self.key);
            soundcraft_model::multi_mono::set_settings(&mut session.edit, address.track, address.slot, self.mono_settings);
            plugin_aux::clear_slot(&mut session.edit, address.track, Some(address.slot));
            if let Some(plugin) = plugin {
                for (port, bus) in self.auxiliary {
                    plugin_aux::set(&mut session.edit, address.track, Some(address.slot), port, &plugin, Some(bus));
                }
            }
        }
    }
}

pub(super) fn run(e: &mut Engine, p: &Value, copy: bool) -> Result<Value> {
    let id = if copy { "mix.insert_copy" } else { "mix.insert_move" };
    let from_track = tracks_required(e, id, p)?.first().copied().ok_or_else(|| bad(id, "select a source track"))?;
    let to_track = track_param(e, id, p, "to_track")?.unwrap_or(from_track);
    let from_slot = slot_of(p, "from", INSERT_SLOTS).ok_or_else(|| bad(id, "`from` must name an insert slot"))?;
    let to_slot = slot_of(p, "to", INSERT_SLOTS).ok_or_else(|| bad(id, "`to` must name an insert slot"))?;
    let from = Address { track: from_track, slot: from_slot };
    let to = Address { track: to_track, slot: to_slot };
    let in_place = from_track == to_track && !copy;
    if in_place && from_slot == to_slot {
        return Ok(json!({}));
    }

    let session = e.session();
    let source = Contents::read(session, from).ok_or_else(|| bad(id, "no source insert slot"))?;
    let destination = Contents::read(session, to).ok_or_else(|| bad(id, "no destination insert slot"))?;
    if !in_place {
        let insert = source.insert.as_ref().ok_or_else(|| bad(id, "empty source slot"))?;
        let track = session.track(to.track).ok_or_else(|| bad(id, "no destination track"))?;
        if !track.kind.is_audio_path() || source.key.is_some() && !sidechain::supports_insert_key(track.kind, &insert.plugin) {
            return Err(bad(id, "destination does not support this insert and its routing"));
        }
        if destination.insert.is_some() || destination.lanes.iter().any(|lane| !lane.points.is_empty()) {
            return Err(bad(id, "destination insert slot must be empty without recorded automation"));
        }
    }

    let session = e.session_mut();
    if in_place {
        destination.write(session, from);
    } else if !copy {
        Contents::default().write(session, from);
    }
    source.write(session, to);
    Ok(if in_place { json!({}) } else { json!({"track": to.track, "slot": to.slot}) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use soundcraft_model::{ChannelFormat, Clip, Route, SourceAudio, SourceId, TrackKind, plugin_automation_arm_flag};
    use soundcraft_time::Range;
    use std::sync::Arc;

    #[test]
    fn an_automated_insert_copies_independently_and_moves_with_identical_playback_and_one_undo() {
        let mut session = Session::default();
        let source = SourceId(1);
        let range = Range::new(0, 16_000);
        session.pool.insert(
            source,
            Arc::new(SourceAudio::new(craft_audio::AudioBuffer { sample_rate: session.sample_rate.hz(), channels: vec![vec![0.25; 16_000]] })),
        );
        let tracks = ["First", "Second", "Third"].map(|name| {
            let bus = session.add_bus(name, ChannelFormat::Mono);
            let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some(name));
            let clip = Clip::audio(session.new_clip_id(), "Generated source", source, 0, 0, range.end);
            let t = session.track_mut(track).unwrap();
            t.mixer.output = Route::Bus(bus);
            t.playlist_mut().unwrap().clips.push(clip);
            (track, bus)
        });
        let [(first, first_bus), (second, second_bus), (third, third_bus)] = tracks;
        let param = |slot| AutoParam::Plugin { slot, param: "gain".into() };
        let render = |e: &Engine, bus| soundcraft_mix::render_bus(e.session(), bus, range, 128);
        let mut e = Engine::new(session);
        e.execute("mix.insert", &json!({"track": first, "slot": 0, "plugin": "gain", "preset": "Original ride", "auto_arm": true})).unwrap();
        e.execute("mix.insert_state", &json!({"track": first, "slot": 0, "state": "AQID"})).unwrap();
        let original = e.session_mut().track_mut(first).unwrap().lane_mut(&param(0));
        original.set_point(0, -18.0);
        original.set_point(4_000, -18.0);
        original.set_point(8_000, -6.0);
        let original = original.clone();
        // Gain smooths over 20 ms. Measure both plateaus after its smoother has settled.
        let heard = render(&e, first_bus);
        assert!(heard[0][14_000] > heard[0][3_500] * 2.0);

        e.execute("mix.insert_copy", &json!({"track": first, "from": 0, "to_track": second, "to": "c"})).unwrap();
        let copied = e.session().track(second).unwrap();
        assert_eq!(copied.lane(&param(2)).unwrap().points, original.points);
        assert_eq!(copied.mixer.inserts[2], e.session().track(first).unwrap().mixer.inserts[0]);
        assert!(e.session().edit.flag(&plugin_automation_arm_flag(second, 2, "gain")));
        assert_eq!(render(&e, second_bus), heard);

        e.session_mut().track_mut(second).unwrap().lane_mut(&param(2)).set_point(8_000, -30.0);
        let changed = render(&e, second_bus);
        assert!(changed[0][14_000] < heard[0][14_000] * 0.6);
        assert_eq!(render(&e, first_bus), heard);
        assert!(e.execute("mix.insert_move", &json!({"track": second, "from": 2, "to_track": first, "to": 0})).is_err());

        e.execute("mix.insert_move", &json!({"track": second, "from": 2, "to_track": third, "to": 4})).unwrap();
        let moved = e.session().track(third).unwrap();
        assert_eq!(moved.mixer.inserts[4].as_ref().unwrap().state_bytes(), Some(vec![1, 2, 3]));
        assert!(moved.lane(&param(4)).is_some());
        assert!(e.session().track(second).unwrap().lane(&param(2)).is_none());
        assert_eq!(render(&e, third_bus), changed);
        assert!(e.undo());
        assert!(e.session().track(third).unwrap().mixer.inserts[4].is_none());
        assert_eq!(render(&e, second_bus), changed);
        assert_eq!(e.session().track(first).unwrap().lane(&param(0)), Some(&original));
    }
}
