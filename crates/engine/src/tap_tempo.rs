//! Tap-tempo estimation from elapsed input timestamps in seconds.

pub const MIN_TAPS: usize = 4;
pub const MAX_TAPS: usize = 9;
pub const MAX_TAP_GAP: f64 = 60.0 / 5.0;
const MIN_TAP_GAP: f64 = 60.0 / 1000.0;

pub(crate) fn estimate(taps: &[f64]) -> Result<f64, &'static str> {
    if !(MIN_TAPS..=MAX_TAPS).contains(&taps.len()) {
        return Err("give four to nine tap timestamps");
    }
    if taps.iter().any(|tap| !tap.is_finite()) || taps.windows(2).any(|pair| pair[1] <= pair[0]) {
        return Err("tap timestamps must be finite and strictly increasing");
    }
    let mut intervals: Vec<_> = taps.windows(2).map(|pair| pair[1] - pair[0]).filter(|gap| (MIN_TAP_GAP..=MAX_TAP_GAP).contains(gap)).collect();
    if intervals.len() < 2 {
        return Err("too few tap intervals were within the tempo range");
    }
    intervals.sort_unstable_by(f64::total_cmp);
    let median = (intervals[(intervals.len() - 1) / 2] + intervals[intervals.len() / 2]) * 0.5;
    if intervals.iter().filter(|gap| (**gap - median).abs() <= median * 0.25).count() < 2 {
        return Err("tap a steady rhythm to measure the tempo");
    }
    Ok((6000.0 / median).round() / 100.0)
}
