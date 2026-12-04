//! Map linear-amplitude interchange curves to SoundCraft's editable dB breakpoints.
use super::{ImportVolumePoint, Result, invalid};
use soundcraft_model::{AutoParam, AutomationLane, AutomationPoint};

pub(super) const MAX_SOURCE_VOLUME_POINTS: usize = 8192;
pub(super) const MAX_EDITABLE_POINTS: usize = 65_536;
const MAX_CURVE_ERROR_DB: f64 = 0.02;

pub(super) fn lane(points: &[ImportVolumePoint], rate: u32) -> Result<AutomationLane> {
    let (floor, ceiling, _) = AutoParam::Volume.range();
    let min_db = f64::from(floor);
    let max_db = f64::from(ceiling);
    let max_gain = 10.0f64.powf(max_db / 20.0);
    let to_db = |gain: f64| (20.0 * gain.log10()).clamp(min_db, max_db);
    let mut samples = Vec::new();
    for point in points {
        let at = point.time.samples(rate)?;
        if !(0.0..=max_gain).contains(&point.gain) {
            return Err(invalid("volume automation exceeds the supported fader range"));
        }
        if let Some((previous, gain)) = samples.last_mut() {
            if *previous > at {
                return Err(invalid("volume automation points are out of order"));
            }
            if *previous == at {
                *gain = point.gain;
                continue;
            }
        }
        samples.push((at, point.gain));
    }
    let mut lane = AutomationLane::new(AutoParam::Volume);
    if let Some((at, gain)) = samples.first().copied() {
        lane.points.push(AutomationPoint { at, value: to_db(gain) as f32 });
    }
    for pair in samples.windows(2) {
        append_curve(&mut lane.points, pair[0], pair[1], &to_db)?;
    }
    Ok(lane)
}

fn append_curve(output: &mut Vec<AutomationPoint>, (start, a): (i64, f64), (end, b): (i64, f64), to_db: &impl Fn(f64) -> f64) -> Result<()> {
    if output.len() >= MAX_EDITABLE_POINTS {
        return Err(invalid("volume automation needs too many editable points"));
    }
    let width = end - start;
    let middle = start + width / 2;
    let progress = (middle - start) as f64 / width as f64;
    let middle_gain = a + (b - a) * progress;
    let first_db = to_db(a);
    let last_db = to_db(b);
    let native_middle = first_db + (last_db - first_db) * progress;
    if width > 1 && (native_middle - to_db(middle_gain)).abs() > MAX_CURVE_ERROR_DB {
        append_curve(output, (start, a), (middle, middle_gain), to_db)?;
        append_curve(output, (middle, middle_gain), (end, b), to_db)?;
    } else {
        output.push(AutomationPoint { at: end, value: last_db as f32 });
    }
    Ok(())
}
