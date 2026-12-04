use soundcraft_model::{
    AutomationLane, AutomationLaneAccess::Read, EditState, SurroundPan, Track, automation_lane_enabled, surround_automation::SurroundLane,
};
use soundcraft_time::Samples;

pub(crate) struct SurroundAutomation<'a> {
    lanes: [Option<&'a AutomationLane>; 4],
}

impl<'a> SurroundAutomation<'a> {
    pub(crate) fn new(track: &'a Track, edit: &EditState, suspended: bool) -> Self {
        let mut lanes = [None; 4];
        if !suspended && track.mixer.automation_mode.reads() {
            for lane in &track.automation {
                if let Some(param) = SurroundLane::from_param(&lane.param)
                    && lane.enabled
                    && !lane.points.is_empty()
                    && automation_lane_enabled(edit, Read, track.id, &lane.param)
                {
                    lanes[param as usize] = Some(lane);
                }
            }
        }
        Self { lanes }
    }

    pub(crate) fn active(&self) -> bool {
        self.lanes.iter().any(Option::is_some)
    }

    pub(crate) fn at(&self, at: Samples, mut pan: SurroundPan) -> SurroundPan {
        for (param, lane) in SurroundLane::ALL.into_iter().zip(self.lanes) {
            if let Some(lane) = lane {
                let field = param.field(&mut pan);
                let value = lane.value_at(at, *field);
                let (lo, hi) = param.range();
                if value.is_finite() {
                    *field = value.clamp(lo, hi);
                }
            }
        }
        pan
    }
}
