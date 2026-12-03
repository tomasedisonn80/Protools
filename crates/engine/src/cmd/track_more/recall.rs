use crate::Result;
use crate::cmd::bad;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use soundcraft_model::{AutomationLane, MAX_COMMENT_CHARS, Mixer, Track, truncate_chars};
use soundcraft_time::MAX_POSITION;

/// Which categories a saved track preset applies when recalled.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PresetRecall {
    pub mixer: bool,
    pub inserts: bool,
    pub sends: bool,
    pub instrument: bool,
    pub automation: bool,
    pub comments: bool,
}

impl PresetRecall {
    /// Defaults for existing single-track presets.
    pub const LEGACY: Self = Self { mixer: true, inserts: true, sends: true, instrument: true, automation: false, comments: false };
    /// Existing folder templates also restore comments.
    pub const FOLDER: Self = Self { comments: true, ..Self::LEGACY };

    pub(super) fn apply(self, track: &mut Track, mixer: &Mixer, automation: Option<&[AutomationLane]>, comments: Option<&str>) {
        if self.mixer {
            let destination = &mut track.mixer;
            let pan = if destination.pan.len() == mixer.pan.len() { &mixer.pan } else { &destination.pan };
            // Keep destination routing and live input state, including when a preset originated on a different track width.
            *destination = Mixer {
                input: destination.input.clone(),
                output: destination.output.clone(),
                vca: destination.vca,
                record_arm: destination.record_arm,
                input_monitor: destination.input_monitor,
                pan: pan.clone(),
                inserts: std::mem::take(&mut destination.inserts),
                sends: std::mem::take(&mut destination.sends),
                ..mixer.clone()
            };
        }
        if self.inserts {
            track.mixer.inserts.clone_from(&mixer.inserts);
        }
        if self.sends {
            track.mixer.sends.clone_from(&mixer.sends);
        }
        if self.automation
            && let Some(lanes) = automation
        {
            track.automation = lanes.to_vec();
            track.mixer.automation_mode = mixer.automation_mode;
        }
        if self.comments
            && let Some(comments) = comments
        {
            track.comments = comments.to_owned();
            truncate_chars(&mut track.comments, MAX_COMMENT_CHARS);
        }
    }
}

pub(super) fn choices(value: &Value, command: &str) -> Result<Option<PresetRecall>> {
    value
        .get("recall")
        .cloned()
        .map(|recall| serde_json::from_value(recall).map_err(|err| bad(command, format!("invalid `recall` choices ({err})"))))
        .transpose()
}

pub(super) fn sanitize_automation(lanes: Option<&mut [AutomationLane]>) {
    for lane in lanes.into_iter().flatten() {
        lane.points.retain(|p| p.value.is_finite());
        let (lo, hi, _) = lane.param.range();
        for point in &mut lane.points {
            point.at = point.at.clamp(-MAX_POSITION, MAX_POSITION);
            point.value = point.value.clamp(lo, hi);
        }
        lane.points.sort_by_key(|point| point.at);
    }
}
