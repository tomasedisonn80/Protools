use crate::cmd::track_more::trim_param;
use soundcraft_model::{AutoParam, AutomationLane, AutomationMode, Track};
use soundcraft_time::Samples;

/// Bake the level and mute performed by a controller into a copy with the VCA assignment removed.
pub(super) fn coalesce(track: &mut Track, vca: &Track, copy_automation: bool) {
    let vca_volume = copy_automation.then(|| volume_lane(vca)).flatten();
    let vca_mute = copy_automation.then(|| mute_lane(vca)).flatten();
    let member_volume = volume_lane(track).cloned();
    track.mixer.mute |= vca.mixer.mute;
    let inherited_mute = vca_mute.filter(|_| !track.mixer.mute);

    if !track.mixer.automation_mode.reads() && (vca_volume.is_some() || inherited_mute.is_some()) {
        // Enabling Read for the inherited data must not bring dormant local automation back in.
        track.automation.retain(|lane| lane.param == trim_param());
        track.mixer.automation_mode = AutomationMode::Read;
    }
    if vca_volume.is_some() && track.mixer.automation_mode == AutomationMode::Write {
        track.mixer.automation_mode = AutomationMode::Read;
    }
    if let Some(inherited_mute) = inherited_mute {
        merge_mute(track, inherited_mute);
    }
    merge_volume(track, member_volume.as_ref(), vca, vca_volume);
}

fn volume_lane(track: &Track) -> Option<&AutomationLane> {
    (track.mixer.automation_mode != AutomationMode::Write && track.mixer.automation_mode.reads())
        .then(|| populated_lane(track, &AutoParam::Volume))
        .flatten()
}

fn mute_lane(track: &Track) -> Option<&AutomationLane> {
    track.mixer.automation_mode.reads().then(|| populated_lane(track, &AutoParam::Mute)).flatten()
}

fn populated_lane<'a>(track: &'a Track, param: &AutoParam) -> Option<&'a AutomationLane> {
    track.lane(param).filter(|lane| !lane.points.is_empty())
}

fn breakpoints<'a>(lanes: impl IntoIterator<Item = Option<&'a AutomationLane>>) -> Vec<Samples> {
    let mut times: Vec<_> = lanes.into_iter().flatten().flat_map(|lane| lane.points.iter().map(|point| point.at)).collect();
    times.sort_unstable();
    times.dedup();
    times
}

fn merge_mute(track: &mut Track, vca: &AutomationLane) {
    let local = mute_lane(track);
    let mut merged = AutomationLane::new(AutoParam::Mute);
    for at in breakpoints([local, Some(vca)]) {
        let muted = local.is_some_and(|lane| lane.value_at(at, 0.0) >= 0.5) || vca.value_at(at, 0.0) >= 0.5;
        merged.set_point(at, if muted { 1.0 } else { 0.0 });
    }
    *track.lane_mut(&AutoParam::Mute) = merged;
}

fn merge_volume(track: &mut Track, local: Option<&AutomationLane>, vca: &Track, vca_volume: Option<&AutomationLane>) {
    let local_fader = track.mixer.volume_db;
    let vca_fader = vca.mixer.volume_db;
    let (minimum, maximum, _) = AutoParam::Volume.range();
    let static_sum = local_fader + vca_fader;
    track.mixer.volume_db = static_sum.clamp(minimum, maximum);
    if vca_fader == 0.0 && vca_volume.is_none() {
        return;
    }

    // Keep the volume lane editable in its normal range. The renderer sums trim and volume
    // before applying the playback limits, so use trim for any excess and keep their sum linear.
    let trim = populated_lane(track, &trim_param());
    let times = breakpoints([local, vca_volume, trim]);
    let mut merged = AutomationLane::new(AutoParam::Volume);
    let mut residual = AutomationLane::new(trim_param());
    let mut needs_residual = false;
    for at in times {
        let db = local.map_or(local_fader, |lane| lane.value_at(at, local_fader)) + vca_volume.map_or(vca_fader, |lane| lane.value_at(at, vca_fader));
        let volume = db.clamp(minimum, maximum);
        needs_residual |= volume != db;
        merged.set_point(at, volume);
        residual.set_point(at, db - volume + trim.map_or(0.0, |lane| lane.value_at(at, 0.0)));
    }
    if local.is_some() || vca_volume.is_some() {
        *track.lane_mut(&AutoParam::Volume) = merged;
    }
    if needs_residual {
        *track.lane_mut(&trim_param()) = residual;
    }
}
