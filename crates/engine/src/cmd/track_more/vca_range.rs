//! Bake a VCA controller's effective level and mute into its members over a half-open interval.
use crate::cmd::{bad, range_param, tracks_param};
use crate::{Engine, Result};
use serde_json::{Value, json};
use soundcraft_model::{
    AutoParam, AutomationLane, AutomationLaneAccess::Read, AutomationPoint, Session, Track, TrackId, TrackKind, automation_lane_enabled,
    automation_volume_reads,
};
use soundcraft_time::{Range, Samples};

const COMMAND: &str = "track.coalesce_vca_range";

struct TrackEdit {
    id: TrackId,
    volume: AutomationLane,
    mute: Option<AutomationLane>,
    clear_static_mute: bool,
}

pub(super) fn coalesce(e: &mut Engine, p: &Value) -> Result<Value> {
    let range = range_param(e, COMMAND, p)?;
    if range.is_empty() || range.start < 0 {
        return Err(bad(COMMAND, "choose a nonempty time selection"));
    }
    let picked = tracks_param(e, COMMAND, p)?;
    let session = e.session();
    let controllers: Vec<_> =
        session.tracks.iter().filter(|track| track.kind == TrackKind::Vca && (picked.is_empty() || picked.contains(&track.id))).collect();
    if controllers.is_empty() {
        return Err(bad(COMMAND, "select a VCA controller"));
    }
    let mut edits = Vec::new();
    let mut coalesced = Vec::new();
    for controller in controllers {
        let members: Vec<_> = session
            .tracks
            .iter()
            .filter(|track| track.mixer.vca == Some(controller.id.0) && !matches!(track.kind, TrackKind::Vca | TrackKind::Master | TrackKind::Video))
            .collect();
        if members.is_empty() {
            continue;
        }
        if !automation_volume_reads(&session.edit, controller) || members.iter().any(|track| !automation_volume_reads(&session.edit, track)) {
            return Err(bad(COMMAND, "enable volume automation reading on the controller and all its members"));
        }
        let controller_volume = controller.lane(&AutoParam::Volume);
        let controller_mute = controller.lane(&AutoParam::Mute);
        let mute_times = knots(range, controller_mute, None);
        let bake_mute = mute_times.iter().any(|&at| muted(session, controller, at));
        if bake_mute && (!mute_reads(session, controller) || members.iter().any(|member| !member.mixer.mute && !mute_reads(session, member))) {
            return Err(bad(COMMAND, "enable mute automation reading before coalescing a muted VCA interval"));
        }
        for &member in &members {
            let volume = member.lane(&AutoParam::Volume);
            let summed = knots(range, volume, controller_volume).into_iter().map(|at| {
                let db = value(volume, at, member.mixer.volume_db) + value(controller_volume, at, controller.mixer.volume_db);
                AutomationPoint { at, value: db.clamp(f32::MIN, f32::MAX) }
            });
            let volume = splice(volume, AutoParam::Volume, member.mixer.volume_db, range, summed);
            let mute = (bake_mute && !member.mixer.mute).then(|| {
                let lane = member.lane(&AutoParam::Mute);
                let points = knots(range, lane, controller_mute)
                    .into_iter()
                    .map(|at| AutomationPoint { at, value: f32::from(u8::from(muted(session, member, at) || muted(session, controller, at))) });
                splice(lane, AutoParam::Mute, 0.0, range, points)
            });
            edits.push(TrackEdit { id: member.id, volume, mute, clear_static_mute: false });
        }

        let volume = neutralize(controller_volume, AutoParam::Volume, controller.mixer.volume_db, range);
        let mute = bake_mute.then(|| {
            // A static mute dominates the stored envelope. Materialize that effective state
            // outside the selection so it can become unmuted within the committed range.
            let static_mute = controller.mixer.mute;
            let mut existing = controller_mute.cloned();
            if static_mute && let Some(lane) = &mut existing {
                for point in &mut lane.points {
                    point.value = 1.0;
                }
            }
            neutralize(existing.as_ref(), AutoParam::Mute, f32::from(u8::from(static_mute)), range)
        });
        edits.push(TrackEdit { id: controller.id, volume, mute, clear_static_mute: bake_mute && controller.mixer.mute });
        coalesced.push(json!({"vca": controller.id, "members": members.iter().map(|member| member.id).collect::<Vec<_>>() }));
    }

    if !edits.is_empty() {
        let session = e.session_mut();
        for edit in edits {
            if let Some(track) = session.track_mut(edit.id) {
                *track.lane_mut(&AutoParam::Volume) = edit.volume;
                if let Some(mute) = edit.mute {
                    *track.lane_mut(&AutoParam::Mute) = mute;
                }
                if edit.clear_static_mute {
                    track.mixer.mute = false;
                }
            }
        }
    }
    Ok(json!({"coalesced": coalesced, "start": range.start, "end": range.end}))
}

fn value(lane: Option<&AutomationLane>, at: Samples, fallback: f32) -> f32 {
    lane.map_or(fallback, |lane| lane.value_at(at, fallback))
}

fn mute_reads(session: &Session, track: &Track) -> bool {
    track.mixer.automation_mode.reads() && automation_lane_enabled(&session.edit, Read, track.id, &AutoParam::Mute)
}

fn muted(session: &Session, track: &Track, at: Samples) -> bool {
    track.mixer.mute || (mute_reads(session, track) && value(track.lane(&AutoParam::Mute), at, 0.0) >= 0.5)
}

fn knots(range: Range, a: Option<&AutomationLane>, b: Option<&AutomationLane>) -> Vec<Samples> {
    let mut times = vec![range.start, range.end - 1];
    for lane in [a, b].into_iter().flatten() {
        times.extend(lane.points.iter().filter_map(|point| (range.start < point.at && point.at < range.end).then_some(point.at)));
    }
    times.sort_unstable();
    times.dedup();
    times
}

fn neutralize(lane: Option<&AutomationLane>, param: AutoParam, fallback: f32, range: Range) -> AutomationLane {
    let first = AutomationPoint { at: range.start, value: 0.0 };
    let last = (range.end > range.start + 1).then_some(AutomationPoint { at: range.end - 1, value: 0.0 });
    splice(lane, param, fallback, range, std::iter::once(first).chain(last))
}

/// Retain the curve on both sides of the edited range. The first sample outside it must read
/// its original value, including where the boundary lies between existing breakpoints.
fn splice(
    original: Option<&AutomationLane>,
    param: AutoParam,
    fallback: f32,
    range: Range,
    points: impl Iterator<Item = AutomationPoint>,
) -> AutomationLane {
    let before = (range.start > 0).then(|| AutomationPoint { at: range.start - 1, value: value(original, range.start - 1, fallback) });
    let after = AutomationPoint { at: range.end, value: value(original, range.end, fallback) };
    let mut lane = original.cloned().unwrap_or_else(|| AutomationLane::new(param));
    let first = before.map_or(range.start, |point| point.at);
    let lo = lane.points.partition_point(|point| point.at < first);
    let hi = lane.points.partition_point(|point| point.at <= range.end);
    lane.points.splice(lo..hi, before.into_iter().chain(points).chain([after]));
    lane
}

#[cfg(test)]
mod tests {
    use super::*;
    use soundcraft_model::{ChannelFormat, Clip, SourceAudio, SourceId};
    use std::sync::Arc;

    #[test]
    fn bounded_vca_coalesce_preserves_gain_mute_audio_and_controller_data_outside() {
        for static_mute in [false, true] {
            let frames = 4_800;
            let mut session = Session::default();
            let source = SourceId(70);
            session.pool.insert(
                source,
                Arc::new(SourceAudio::new(craft_audio::AudioBuffer { sample_rate: session.sample_rate.hz(), channels: vec![vec![0.25; frames]] })),
            );
            let master = session.add_track(TrackKind::Vca, ChannelFormat::Mono, Some("Master"));
            let controller = session.track_mut(master).unwrap();
            controller.mixer.mute = static_mute;
            for (at, db) in [(0, -12.0), (1_200, -6.0), (2_500, 0.0), (3_600, -4.0), (4_700, -12.0)] {
                controller.lane_mut(&AutoParam::Volume).set_point(at, db);
            }
            if !static_mute {
                for (at, value) in [(0, 0.0), (1_300, 1.0), (1_500, 0.0), (2_900, 1.0), (3_400, 0.0), (4_200, 1.0), (4_300, 0.0)] {
                    controller.lane_mut(&AutoParam::Mute).set_point(at, value);
                }
            }
            let original = controller.automation.clone();
            let mut members = Vec::new();
            for (index, pan) in [-1.0, 1.0].into_iter().enumerate() {
                let id = session.add_track(TrackKind::Audio, ChannelFormat::Mono, None);
                let clip = Clip::audio(session.new_clip_id(), "Generated tone", source, 0, 0, frames as i64);
                let member = session.track_mut(id).unwrap();
                member.playlist_mut().unwrap().clips.push(clip);
                member.mixer.vca = Some(master.0);
                member.mixer.pan = vec![pan];
                member.lane_mut(&AutoParam::Volume).set_point(0, -6.0 * index as f32);
                member.lane_mut(&AutoParam::Volume).set_point(3_880, -18.0);
                member.lane_mut(&AutoParam::Mute).set_point(0, 0.0);
                member.lane_mut(&AutoParam::Mute).set_point(2_000, 1.0);
                member.lane_mut(&AutoParam::Mute).set_point(2_100, 0.0);
                members.push(id);
            }
            let render = |session: &Session| soundcraft_mix::render_range(session, Range::new(0, frames as i64), 127);
            let before = render(&session);
            if !static_mute {
                assert!(before[0][1_250] > 0.0 && before[0][1_350] == 0.0 && before[0][1_550] > 0.0);
            }

            let mut engine = Engine::new(session);
            let range = Range::new(900, 3_200);
            engine.execute("edit.select", &json!({"tracks": [master], "start": range.start, "end": range.end})).unwrap();
            let result = engine.execute(COMMAND, &json!({})).unwrap();
            assert_eq!(result["coalesced"][0]["members"], json!(members));
            let session = engine.session();
            let after = render(session);
            for (a, b) in before.iter().flatten().zip(after.iter().flatten()) {
                assert!((a - b).abs() < 1e-6, "static mute {static_mute}: {a} before, {b} after");
            }
            let controller = session.track(master).unwrap();
            assert!(!controller.mixer.mute);
            assert_eq!(controller.lane(&AutoParam::Volume).unwrap().value_at(2_000, 0.0), 0.0);
            assert_eq!(controller.lane(&AutoParam::Mute).unwrap().value_at(1_350, 0.0), 0.0);
            assert!(session.track(members[0]).unwrap().lane(&AutoParam::Mute).unwrap().value_at(1_350, 0.0) >= 0.5);
            for lane in &original {
                let rewritten = controller.lane(&lane.param).unwrap();
                for point in lane.points.iter().filter(|point| point.at < range.start || point.at >= range.end) {
                    assert!(rewritten.points.contains(point));
                }
            }

            assert!(engine.undo());
            assert_eq!(render(engine.session()), before);
            assert!(engine.redo());
            if !static_mute {
                engine.execute("automation.set_point", &json!({"track": master, "param": "volume", "at": 3_900, "value": 2.0})).unwrap();
                let changed = render(engine.session());
                assert!((after[0][3_900] - changed[0][3_900]).abs() > 0.01);
                assert_eq!(after[0][2_400], changed[0][2_400], "only the outside interval still responds to the VCA point");
            }
        }
    }
}
